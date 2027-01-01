//! A local, serial request stream. Only this process can turn a picker result into a path.
pub use crate::deploy::progress::{DeploymentPhase, DeploymentProgress, DeploymentProgressUpdate};
use crate::{
    deploy::{Operation, game},
    fsx,
    model::{self, Edit, Options, Selection},
    plan::{self, Destination, Plan},
    store::{self, Save, Scan, Store},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    version: u32,
    request_id: String,
    session_id: Option<String>,
    expected_rev: Option<u64>,
    request_key: Option<String>,
    method: String,
    input: Value,
}
fn args<T: DeserializeOwned>(v: &Value) -> Result<T> {
    serde_json::from_value(v.clone()).context("BAD_INPUT 参数不完整或格式有误")
}
macro_rules! input{($v:expr, $($field:ident:$ty:ty),* $(,)?)=>{
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    struct Input{$($field:$ty,)*}
    let Input{$($field,)*}=args::<Input>($v)?;
}}
fn empty(v: &Value) -> Result<()> {
    ensure!(
        v.as_object().is_some_and(|o| o.is_empty()),
        "BAD_INPUT 此操作不接受额外参数"
    );
    Ok(())
}

#[derive(Debug)]
struct Grant {
    kind: String,
    path: PathBuf,
    identity: fsx::Identity,
    directory: bool,
    parent: Option<String>,
}
impl Grant {
    fn check(&self) -> Result<()> {
        if self.kind == "modsRoot" {
            crate::arsenal::check_mods_root(&self.path)?;
        }
        if self.directory {
            fsx::is_dir_id(&self.path, self.identity)
        } else {
            let path = fsx::strict(&self.path)?;
            let now = fsx::file_id(&fsx::plain(&path, false)?)?;
            ensure!(
                now.volume == self.identity.volume && now.index == self.identity.index,
                "SOURCE_CHANGED 原文件已被替换，请重新选择"
            );
            Ok(())
        }
    }
}
struct ScanSlot {
    id: String,
    source_ref: String,
    scan: Scan,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportChoice {
    options: Options,
    enable: bool,
    independent: bool,
}
enum Pending {
    Import(ImportChoice, String),
    Selection(String, Selection),
    Loader(Option<String>, Option<Options>),
    ArsenalInventory(Box<crate::arsenal::Inventory>, String),
    Migration(Box<crate::arsenal::Migration>, [String; 2]),
    Edit(String, Vec<Edit>),
    Deployment(Plan),
    GameDeployment(Box<game::GamePreview>),
    Adoption(Box<game::adoption::Adoption>, [String; 2]),
    Handoff(game::adoption::Handoff),
    Export(Plan, Destination, String),
    Remove(String, String),
}
impl Pending {
    fn sources(&self) -> &[String] {
        match self {
            Self::Import(_, id) | Self::Export(_, _, id) | Self::ArsenalInventory(_, id) => {
                std::slice::from_ref(id)
            }
            Self::Migration(_, ids) | Self::Adoption(_, ids) => ids,
            _ => &[],
        }
    }
}
struct Preview {
    id: String,
    digest: String,
    rev: u64,
    pending: Pending,
}
pub struct Session {
    id: String,
    program: PathBuf,
    store: Option<Store>,
    grants: HashMap<String, Grant>,
    scan: Option<ScanSlot>,
    preview: Option<Preview>,
    #[cfg(windows)]
    system_settings_ref: Option<String>,
    #[cfg(windows)]
    settings_edits: HashMap<String, crate::settings::live::Grant>,
    pub closed: bool,
}
impl Session {
    pub fn loader_runtime(&mut self, mod_id: Option<&str>) -> Result<Value> {
        let store = self.store_mut()?;
        let Some(mod_id) = mod_id.or(store.state.loader.as_deref()) else {
            return Ok(Value::Null);
        };
        let work = store.state.work(mod_id)?;
        if !work.loader {
            return Ok(Value::Null);
        }
        let build = work.selected.build_id.clone();
        let package = store.get(&build)?;
        match model::recognize_loader(package.as_ref()) {
            model::LoaderRecognition::Known(release) => Ok(crate::loader_runtime::report(release)),
            _ => Ok(Value::Null),
        }
    }
    #[cfg(windows)]
    pub fn grant_system_settings(&mut self) -> Result<(String, PathBuf)> {
        let root = crate::settings::system_settings_root()
            .context("SETTINGS_READ_ONLY 无法核实 Windows 当前用户的 MOD 设置位置")?;
        self.settings_edits.clear();
        if let Some(old) = self.system_settings_ref.take() {
            self.release(vec![old]);
        }
        let reference = self.grant("modSettingsRoot", &root)?;
        self.system_settings_ref = Some(reference.clone());
        Ok((reference, root))
    }

    #[cfg(windows)]
    pub fn authorize_settings_edit(
        &mut self,
        root_reference: &str,
        id: &str,
        revision: &str,
    ) -> Result<Value> {
        ensure!(
            self.system_settings_ref.as_deref() == Some(root_reference),
            "SETTINGS_READ_ONLY 手动位置和包内默认值仅可另存"
        );
        let path = self.source(root_reference, "modSettingsRoot")?;
        let grant = crate::settings::live::Grant::authorize(self.store()?, path, id, revision)?;
        let reference = model::id();
        let view = json!({"sourceRef":reference,"settingsRevision":grant.revision()});
        self.settings_edits.clear();
        self.settings_edits.insert(reference, grant);
        Ok(view)
    }

    pub fn launch_game(&mut self, expected_revision: u64) -> Result<()> {
        ensure!(
            !self.closed && !self.id.is_empty() && self.rev() == expected_revision,
            "STALE_PLAN 资料库已经变化，请重新确认启动"
        );
        game::launch(self.store_mut()?)
    }

    pub fn new(program: &Path) -> Result<Self> {
        Ok(Self {
            id: String::new(),
            program: fsx::directory(program)?,
            store: None,
            grants: HashMap::new(),
            scan: None,
            preview: None,
            #[cfg(windows)]
            system_settings_ref: None,
            #[cfg(windows)]
            settings_edits: HashMap::new(),
            closed: false,
        })
    }
    pub fn handle(&mut self, v: Value) -> Value {
        self.handle_request(v, None)
    }

    pub fn handle_with_deployment_progress(
        &mut self,
        v: Value,
        progress: &DeploymentProgress,
    ) -> Value {
        self.handle_request(v, Some(progress))
    }

    fn handle_request(&mut self, v: Value, progress: Option<&DeploymentProgress>) -> Value {
        let id = v
            .get("requestId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let res = args::<Request>(&v).and_then(|r| self.process(r, progress));
        let rev = self.rev();
        match res {
            Ok(result) => json!({"requestId":id,"workspaceRev":rev,"result":result}),
            Err(err) => {
                // Keep the first public error code even under a context such as a patch name.
                // Do not include the rest of the chain, which can contain local paths or values.
                let (code, readable) = err
                    .chain()
                    .find_map(|cause| {
                        let msg = cause.to_string();
                        let (raw, detail) = msg.split_once([' ', ':', '：'])?;
                        (!raw.is_empty()
                            && raw.len() <= 48
                            && raw
                                .chars()
                                .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()))
                        .then(|| {
                            (
                                raw.to_owned(),
                                detail.trim_start_matches([' ', ':', '：']).to_owned(),
                            )
                        })
                    })
                    .unwrap_or_else(|| ("FAILED".to_owned(), err.to_string()));
                let text: String = readable.chars().take(500).collect();
                json!({"requestId":id,"workspaceRev":rev,"error":{"code":code,"message":text}})
            }
        }
    }
    fn rev(&self) -> u64 {
        self.store.as_ref().map_or(0, |s| s.state.rev)
    }
    fn store(&self) -> Result<&Store> {
        self.store.as_ref().context("NO_WORKSPACE 请先打开资料库")
    }
    fn store_mut(&mut self) -> Result<&mut Store> {
        self.store.as_mut().context("NO_WORKSPACE 请先打开资料库")
    }
    fn source(&self, id: &str, kind: &str) -> Result<&Path> {
        let grant = self.checked_grant(id)?;
        ensure!(grant.kind == kind, "REF_MISMATCH 不能将所选位置用于此操作");
        Ok(&grant.path)
    }
    fn checked_grant(&self, id: &str) -> Result<&Grant> {
        let grant = self
            .grants
            .get(id)
            .context("REF_EXPIRED 位置已失效，请重新选择")?;
        if let Some(parent) = &grant.parent {
            self.checked_grant(parent)?;
        }
        grant.check()?;
        Ok(grant)
    }
    fn release(&mut self, mut refs: Vec<String>) {
        while let Some(id) = refs.pop() {
            if self.grants.remove(&id).is_some() {
                refs.extend(
                    self.grants
                        .iter()
                        .filter(|(_, grant)| grant.parent.as_ref() == Some(&id))
                        .map(|(key, _)| key.clone()),
                );
            }
            let drop_scan = self
                .scan
                .as_ref()
                .is_some_and(|s| s.id == id || s.source_ref == id);
            if drop_scan {
                self.scan = None;
            }
            if self.preview.as_ref().is_some_and(|p| {
                p.id == id
                    || p.pending.sources().contains(&id)
                    || (drop_scan && matches!(p.pending, Pending::Import(..)))
            }) {
                self.preview = None;
            }
        }
    }
    fn grant(&mut self, kind: &str, path: &Path) -> Result<String> {
        ensure!(
            self.grants.len() < 300,
            "LIMIT 已打开太多来源，请关闭未用的预览"
        );
        if kind == "modsRoot" {
            crate::arsenal::check_mods_root(path)?;
        }
        let p = match kind {
            "workspaceRoot" | "exportParent" | "modsRoot" | "modSettingsRoot" => {
                fsx::directory(path)?
            }
            "gameRoot" => fsx::local_existing(path, true)
                .context("BAD_GAME_TARGET 请选择本地的 Steam 游戏安装目录")?,
            "package" | "arsenalData" => fsx::strict(path)?,
            _ => bail!("BAD_INPUT 不支持这种来源"),
        };
        if kind != "workspaceRoot" {
            let s = self.store()?;
            ensure!(
                !fsx::overlap(&p, &s.root),
                "BAD_PATH 所选目录不能包含资料库或位于其中"
            );
        }
        let directory = p.is_dir();
        let identity = if directory {
            fsx::directory_id(&p)?
        } else {
            fsx::file_id(&fsx::plain(&p, false)?)?
        };
        let id = model::id();
        self.grants.insert(
            id.clone(),
            Grant {
                kind: kind.to_owned(),
                path: p,
                identity,
                directory,
                parent: None,
            },
        );
        Ok(id)
    }
    fn workspace_path(&self) -> PathBuf {
        let data = self.program.join("Data");
        // A partial legacy library must be diagnosed, never silently replaced by an empty one.
        if data.join("Runtime").is_dir()
            && ["DiveCrate.sqlite3", "workspace.lock", "objects", "staging"]
                .iter()
                .all(|name| {
                    fs::symlink_metadata(data.join(name))
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                })
        {
            data.join("Library")
        } else {
            data
        }
    }

    fn probe(&self) -> Value {
        let loc = self.workspace_path();
        let has = loc.join("DiveCrate.sqlite3").is_file();
        let safe = !fsx::on_c(&self.program)
            && !fsx::game_like(&self.program)
            && match fs::symlink_metadata(&loc) {
                Ok(m) => {
                    !fsx::link(&m)
                        && m.is_dir()
                        && fsx::directory(&loc).is_ok_and(|p| !fsx::on_c(&p))
                }
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            };
        json!({"sessionId":self.id,"location":fsx::display(&loc),"canDefault":safe,"exists":has,
            "onC":fsx::on_c(&self.program),"platform":std::env::consts::OS,"version":env!("CARGO_PKG_VERSION")})
    }
    fn remember(&mut self, pending: Pending, mut view: Value) -> Result<Value> {
        let rev = self.rev();
        let id = model::id();
        let hash = model::digest(&(&self.id, &id, rev, &view))?;
        view["previewRef"] = json!(id);
        view["digest"] = json!(hash);
        self.preview = Some(Preview {
            id,
            digest: hash,
            rev,
            pending,
        });
        Ok(view)
    }
    fn take(&mut self, v: &Value) -> Result<(Pending, String)> {
        input!(v,preview_ref:String,digest:String);
        let p = self.preview.as_ref().context("PREVIEW_STALE 请重新预览")?;
        ensure!(
            p.id == preview_ref && p.digest == digest && p.rev == self.rev(),
            "PREVIEW_STALE 选择或资料库已经变化，请重新预览"
        );
        for id in p.pending.sources() {
            self.checked_grant(id)?;
        }
        Ok((self.preview.take().unwrap().pending, digest))
    }
    fn process(&mut self, r: Request, progress: Option<&DeploymentProgress>) -> Result<Value> {
        ensure!(r.version == 1, "VERSION_MISMATCH 界面与核心版本不兼容");
        ensure!(
            !self.closed && !r.request_id.is_empty() && r.request_id.len() <= 100,
            "SESSION_CLOSED 会话已结束"
        );
        let v = &r.input;
        if r.method == "openSession" {
            empty(v)?;
            ensure!(self.id.is_empty(), "SESSION_EXISTS 已经打开会话");
            self.id = model::id();
            return Ok(self.probe());
        }
        ensure!(
            !self.id.is_empty() && r.session_id.as_ref() == Some(&self.id),
            "SESSION_EXPIRED 会话已过期"
        );
        match r.method.as_str() {
            "closeSession" => {
                empty(v)?;
                self.closed = true;
                self.grants.clear();
                self.preview = None;
                self.scan = None;
                self.store = None;
                #[cfg(windows)]
                {
                    self.system_settings_ref = None;
                    self.settings_edits.clear();
                }
                return Ok(json!({}));
            }
            "grantSource" => {
                input!(v,kind:String,native_selection:PathBuf);
                let rid = self.grant(&kind, &native_selection)?;
                return Ok(json!({"sourceRef":rid}));
            }
            "release" => {
                input!(v,refs:Vec<String>);
                #[cfg(windows)]
                {
                    if self
                        .system_settings_ref
                        .as_ref()
                        .is_some_and(|root| refs.contains(root))
                    {
                        self.system_settings_ref = None;
                        self.settings_edits.clear();
                    }
                    for reference in &refs {
                        self.settings_edits.remove(reference);
                    }
                }
                self.release(refs);
                return Ok(json!({}));
            }
            "bindWorkspace" => {
                input!(v,mode:String,workspace_root_ref:Option<String>);
                ensure!(
                    self.store.is_none() && r.expected_rev == Some(0) && r.request_key.is_some(),
                    "ALREADY_BOUND 请先关闭当前资料库"
                );
                ensure!(
                    mode == "create" || mode == "open",
                    "BAD_INPUT 选择打开或新建资料库"
                );
                let path = if let Some(rid) = workspace_root_ref {
                    self.source(&rid, "workspaceRoot")?.to_owned()
                } else {
                    ensure!(
                        self.probe()["canDefault"] == true,
                        "CHOOSE_LOCATION 默认目录在 C 盘或不可写，请选择位置"
                    );
                    self.workspace_path()
                };
                let mut store = Store::open(&path, mode == "create")?;
                let info = store.brief()?;
                self.store = Some(store);
                self.grants.clear();
                return Ok(info);
            }
            _ => {}
        }
        #[cfg(windows)]
        match r.method.as_str() {
            "saveModSettings" => {
                input!(v,source_ref:String,settings_revision:String,changes:Vec<crate::settings::live::Edit>);
                let key = r
                    .request_key
                    .as_deref()
                    .context("KEY_REQUIRED 操作缺少请求编号")?;
                return self.settings_write_grant(&source_ref)?.save(
                    self.store()?,
                    &settings_revision,
                    changes,
                    key,
                    r.expected_rev,
                );
            }
            "recoverModSettings" => {
                input!(v,source_ref:String,settings_revision:String,operation_id:String,action:String);
                let keep = match action.as_str() {
                    "inspect" => false,
                    "keepCurrent" => true,
                    _ => bail!("BAD_INPUT 只能核对文件或保留可验证的完整现值"),
                };
                let key = r
                    .request_key
                    .as_deref()
                    .context("KEY_REQUIRED 操作缺少请求编号")?;
                ensure!(
                    r.expected_rev == Some(self.rev()),
                    "STALE_REV 资料库已经变化，请先刷新再操作"
                );
                return self.settings_write_grant(&source_ref)?.recover(
                    self.store()?,
                    &settings_revision,
                    &operation_id,
                    keep,
                    key,
                );
            }
            _ => {}
        }
        if matches!(
            r.method.as_str(),
            "createProfile"
                | "renameProfile"
                | "selectProfile"
                | "deleteProfile"
                | "editMetadata"
                | "editUpdateSource"
                | "editUpdatePreferences"
                | "commitEdits"
                | "commitImport"
                | "commitLoader"
                | "commitModSelection"
                | "applyPlan"
                | "bindGameTarget"
                | "commitGameDeployment"
                | "recoverGameDeployment"
                | "releaseGameTarget"
                | "commitArsenalAdoption"
                | "commitArsenalHandoff"
                | "removeBuilds"
                | "saveSettingsCopy"
                | "verifyOutput"
                | "dismissOutput"
                | "commitMigration"
                | "reviewMigration"
        ) {
            let key = r
                .request_key
                .as_deref()
                .context("KEY_REQUIRED 操作缺少请求编号")?;
            ensure!((1..=128).contains(&key.len()), "KEY_REQUIRED 请求编号无效");
            let intent = model::digest(&(&r.method, v))?;
            if let Some(prior) = self.store()?.replay(key, &intent)? {
                return Ok(prior);
            }
            ensure!(
                r.expected_rev == Some(self.rev()),
                "STALE_REV 资料库已经变化，请先刷新再操作"
            );
            let result = self.write(&r.method, v, key, &intent, progress)?;
            self.preview = None;
            return Ok(result);
        }
        self.query(&r.method, v)
    }

    fn query(&mut self, method: &str, v: &Value) -> Result<Value> {
        match method {
            "getWorkspace" => {
                empty(v)?;
                self.store_mut()?.brief()
            }
            "discoverArsenal" => {
                empty(v)?;
                self.store()?;
                Ok(crate::arsenal::discover())
            }
            "inspectMigration" => {
                input!(v,data_ref:String);
                let data = self.source(&data_ref, "arsenalData")?;
                let (inventory, view) = crate::arsenal::inspect(self.store()?, data)?;
                self.remember(
                    Pending::ArsenalInventory(Box::new(inventory), data_ref),
                    view,
                )
            }
            "previewMigration" => {
                input!(v,data_ref:Option<String>,mods_ref:String,top:Option<bool>,inventory_ref:Option<String>,inventory_digest:Option<String>,profile_keys:Option<Vec<String>>);
                let mods = self.source(&mods_ref, "modsRoot")?;
                let (data_ref, migration, view) =
                    match (data_ref, inventory_ref, inventory_digest, profile_keys) {
                        (Some(data_ref), None, None, None) => {
                            let data = self.source(&data_ref, "arsenalData")?;
                            let (migration, view) =
                                crate::arsenal::preview(self.store()?, data, mods, top)?;
                            (data_ref, migration, view)
                        }
                        (None, Some(id), Some(digest), Some(keys)) => {
                            let saved = self
                                .preview
                                .as_ref()
                                .context("PREVIEW_STALE 请重新列出 Arsenal 预设")?;
                            ensure!(
                                saved.id == id && saved.digest == digest && saved.rev == self.rev(),
                                "PREVIEW_STALE 预设来源或资料库已经变化"
                            );
                            let Pending::ArsenalInventory(inventory, data_ref) = &saved.pending
                            else {
                                bail!("REF_MISMATCH 请先列出 Arsenal 预设")
                            };
                            self.source(data_ref, "arsenalData")?;
                            let (migration, view) = crate::arsenal::preview_inventory(
                                self.store()?,
                                inventory,
                                mods,
                                Some(&keys),
                                top,
                            )?;
                            (data_ref.clone(), migration, view)
                        }
                        _ => bail!("BAD_INPUT 请提供原来源引用，或完整的预设清单和选择"),
                    };
                self.remember(
                    Pending::Migration(Box::new(migration), [data_ref, mods_ref]),
                    view,
                )
            }
            "confirmMappings" => {
                input!(v,preview_ref:String,digest:String,resolutions:std::collections::BTreeMap<String,String>);
                let (pending, _) = self.take(&json!({"previewRef":preview_ref,"digest":digest}))?;
                let Pending::Migration(mut migration, sources) = pending else {
                    bail!("REF_MISMATCH 请选择迁移预览")
                };
                let view =
                    crate::arsenal::confirm_mappings(self.store()?, &mut migration, &resolutions)?;
                self.remember(Pending::Migration(migration, sources), view)
            }
            "listMigrationRows" => {
                input!(v,profile_id:String);
                crate::arsenal::review(self.store()?, &profile_id)
            }
            "verifyLibrary" => {
                empty(v)?;
                self.store()?.verify_all()
            }
            "scanModSettings" => {
                input!(v,settings_root_ref:String);
                let root = self.source(&settings_root_ref, "modSettingsRoot")?;
                let list = crate::settings::inspect(root)?;
                #[cfg(windows)]
                if self.system_settings_ref.as_deref() == Some(settings_root_ref.as_str()) {
                    let pending = crate::settings::live::pending_for_root(self.store()?, root)?;
                    return Ok(json!({"panels":list,"pending":pending}));
                }
                Ok(json!({"panels":list}))
            }
            #[cfg(windows)]
            "getModSettings" => {
                input!(v,source_ref:String);
                self.settings_write_grant(&source_ref)?
                    .inspect_system(self.store()?)
            }
            "getPackageSettings" => {
                input!(v,mod_id:String,build_id:String,id:String);
                self.store_mut()?.package_settings(&mod_id, &build_id, &id)
            }
            "getJob" => {
                input!(v,request_key:String);
                let row = self.store()?.conn.query_row(
                    "SELECT rev,result FROM requests WHERE key=?1",
                    [&request_key],
                    |r| Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?)),
                );
                match row {
                    Ok((rev, body)) => {
                        let result = serde_json::from_str::<Value>(&body)?;
                        let state = match result["state"].as_str() {
                            Some("notCommitted") => "notCommitted",
                            Some("retained") => "retained",
                            _ if result["abandoned"] == true => "unverified",
                            _ => "committed",
                        };
                        Ok(json!({"state":state,"rev":rev,"result":result}))
                    }
                    Err(rusqlite::Error::QueryReturnedNoRows) => {
                        let pending = crate::publication::has_pending(self.store()?, &request_key)?
                            || game::pending_request(self.store()?, &request_key)?;
                        #[cfg(windows)]
                        let pending = pending
                            || crate::settings::live::pending_request(self.store()?, &request_key)?;
                        Ok(json!({"state":if pending {"needsReview"} else {"unknown"}}))
                    }
                    Err(e) => Err(e.into()),
                }
            }
            "discoverPackages" => {
                input!(v,source_ref:String);
                let path = self.source(&source_ref, "package")?.to_owned();
                let mut paths = vec![];
                if path.is_dir() && !path.join("manifest.json").is_file() {
                    discover(&path, &mut paths, 0)?;
                }
                if paths.is_empty() {
                    paths.push(path.clone())
                }
                let mut candidates = vec![];
                for file in paths {
                    let name = if file == path {
                        file.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("MOD")
                            .to_string()
                    } else {
                        file.strip_prefix(&path)?
                            .to_str()
                            .context("BAD_PATH 不支持的文件名")?
                            .to_owned()
                    };
                    let r = if file == path {
                        source_ref.clone()
                    } else {
                        let child = self.grant("package", &file)?;
                        self.grants.get_mut(&child).unwrap().parent = Some(source_ref.clone());
                        child
                    };
                    candidates.push(json!({"sourceRef":r,"name":name}));
                }
                Ok(json!({"candidates":candidates}))
            }
            "scanSources" => {
                input!(v,source_ref:String);
                self.preview = None;
                self.scan = None;
                let path = self.source(&source_ref, "package")?;
                let scan = self.store()?.scan(path)?;
                let pkg = &scan.package;
                let id = model::id();
                let matched = self.store()?.matched(&scan)?;
                let existing = self.store()?.existing(&scan)?.is_some();
                let diff = if let Some(m) = matched.as_ref() {
                    let bid = self.store()?.state.work(m)?.selected.build_id.clone();
                    Some(store::diff(self.store_mut()?.get(&bid)?.as_ref(), pkg))
                } else {
                    None
                };
                let full = model::stats(pkg, &(0..pkg.groups.len()).collect::<Vec<_>>());
                let mut warnings = pkg.warnings.clone();
                let loader_release = match model::recognize_loader(pkg) {
                    model::LoaderRecognition::Known(release) => Some(json!({
                        "version":release.version,
                        "dataHubVersion":release.hub_version,
                        "runtimeVersion":release.runtime_version,
                    })),
                    model::LoaderRecognition::UnverifiedMdl => {
                        warnings.push(model::UNVERIFIED_MDL_NOTE.to_owned());
                        None
                    }
                    model::LoaderRecognition::Other => None,
                };
                let result = json!({"scanRef":id,"name":pkg.name,"description":pkg.description,"guid":pkg.guid,"options":pkg.options,
                    "digest":scan.fingerprint,"loader":loader_release.is_some(),"loaderRelease":loader_release,"warnings":warnings,"summary":full,
                    "matched":matched,"duplicate":existing,"difference":diff});
                self.scan = Some(ScanSlot {
                    id,
                    source_ref,
                    scan,
                });
                Ok(result)
            }
            "getCandidateSummary" => {
                input!(v,scan_ref:String,options:Options);
                let slot = self
                    .scan
                    .as_ref()
                    .filter(|s| s.id == scan_ref)
                    .context("PREVIEW_STALE 请重新读取模组包")?;
                self.checked_grant(&slot.source_ref)?;
                let scan = &slot.scan;
                let indices = options.groups(&scan.package)?;
                Ok(model::stats(&scan.package, &indices))
            }
            "previewImport" => {
                input!(v,scan_ref:String,choice:ImportChoice);
                let slot = self
                    .scan
                    .as_ref()
                    .filter(|s| s.id == scan_ref)
                    .context("PREVIEW_STALE 请重新读取模组包")?;
                self.checked_grant(&slot.source_ref)?;
                let scan = &slot.scan;
                let matched = self.store()?.matched(scan)?;
                let fresh = matched.is_none() || choice.independent;
                let loader = model::known_loader(&scan.package);
                ensure!(
                    !choice.enable || (fresh && !loader),
                    "SELECTION_SHARED 已收藏的 MOD 或主加载器请在库中单独启用"
                );
                ensure!(
                    !choice.independent || (!loader && self.store()?.existing(scan)?.is_none()),
                    "ALREADY_EXISTS 相同内容无需另存"
                );
                let selected = choice.options.groups(&scan.package)?;
                ensure!(
                    !choice.enable || !selected.is_empty(),
                    "UNRESOLVED_CHOICE 请先选择要启用的内容"
                );
                let info = json!({"summary":model::stats(&scan.package,&selected),"fingerprint":scan.fingerprint,"choice":choice,"matched":matched,"fresh":fresh});
                self.remember(Pending::Import(choice, slot.source_ref.clone()), info)
            }
            "getBuild" => {
                input!(v,mod_id:String,build_id:String);
                let w = self.store()?.state.work(&mod_id)?.clone();
                ensure!(w.builds.contains(&build_id), "NOT_FOUND 版本不属于此 MOD");
                let pkg = self.store_mut()?.get(&build_id)?;
                let current = self.store_mut()?.get(&w.selected.build_id)?;
                Ok(
                    json!({"name":pkg.name,"description":pkg.description,"options":pkg.options,"warnings":pkg.warnings,
                    "summary":model::stats(&pkg,&(0..pkg.groups.len()).collect::<Vec<_>>()),"difference":store::diff(&current,&pkg),
                    "suggestions":store::recommendations(&current,&pkg,&w.selected.options)?}),
                )
            }
            "previewEdits" => {
                input!(v,profile_id:String,edits:Vec<Edit>);
                let mut next = self.store()?.state.clone();
                next.edit(&profile_id, &edits)?;
                self.remember(
                    Pending::Edit(profile_id, edits),
                    json!({"members":next.profile()?.members}),
                )
            }
            "previewModSelection" => {
                input!(v,mod_id:String,selection:Selection);
                let w = self.store()?.state.work(&mod_id)?.clone();
                ensure!(
                    w.builds.contains(&selection.build_id),
                    "NOT_FOUND 版本不属于此 MOD"
                );
                let pkg = self.store_mut()?.get(&selection.build_id)?;
                let groups = selection.options.groups(&pkg)?;
                ensure!(
                    w.loader == model::known_loader(&pkg),
                    "LOADER_UNRESOLVED 框架身份无法核实"
                );
                let st = &self.store()?.state;
                if w.loader && st.loader.as_deref() == Some(&mod_id) {
                    ensure!(
                        selection.options.enabled.contains(&0),
                        "LOADER_UNRESOLVED 请先停用主加载器"
                    );
                }
                let impact=st.profiles.iter().filter(|p|w.loader||p.members.iter().any(|m|m.mod_id==mod_id)).map(|p|json!({"id":p.id,"name":p.name,"enabled":if w.loader{st.loader.as_deref()==Some(&mod_id)}else{p.enabled(&mod_id)}})).collect::<Vec<_>>();
                let info = json!({"impacts":impact,"selection":selection,"summary":model::stats(&pkg,&groups),"versionChange":w.selected.build_id!=selection.build_id});
                self.remember(Pending::Selection(mod_id, selection), info)
            }
            "previewLoader" => {
                input!(v,mod_id:Option<String>,options:Option<Options>);
                if let Some(mid) = &mod_id {
                    let w = self.store()?.state.work(mid)?.clone();
                    let selected = options.as_ref().unwrap_or(&w.selected.options);
                    let pkg = self.store_mut()?.get(&w.selected.build_id)?;
                    ensure!(
                        w.loader && selected.enabled.contains(&0) && model::known_loader(&pkg),
                        "LOADER_UNRESOLVED 需要先勾选已核实的主加载器组件"
                    );
                    selected.groups(&pkg)?;
                } else {
                    ensure!(
                        options.is_none(),
                        "BAD_INPUT 停用时不能变更加载器的可选内容"
                    )
                }
                let info = json!({"selected":mod_id,"options":options,"profiles":self.store()?.state.profiles.iter().map(|p|&p.name).collect::<Vec<_>>()});
                self.remember(Pending::Loader(mod_id, options), info)
            }
            "previewRemove" => {
                input!(v,mod_id:String,build_id:String);
                game::protect_build(self.store()?, &build_id)?;
                let s = &self.store()?.state;
                let w = s.work(&mod_id)?;
                ensure!(w.builds.contains(&build_id), "NOT_FOUND 找不到版本");
                ensure!(
                    w.selected.build_id != build_id
                        || (w.builds.len() == 1
                            && !s
                                .profiles
                                .iter()
                                .any(|p| p.members.iter().any(|m| m.mod_id == mod_id))
                            && s.loader.as_deref() != Some(&mod_id)),
                    "IN_USE 仍在使用，请先切换版本或从各套预设中移出"
                );
                let info = json!({"modId":mod_id,"buildId":build_id,"name":w.name});
                self.remember(Pending::Remove(mod_id, build_id), info)
            }
            "analyze" => {
                empty(v)?;
                Ok(plan::compute(self.store_mut()?)?.summary())
            }
            "compareGameDeployment" => {
                empty(v)?;
                game::comparison(self.store_mut()?)
            }
            "previewDeployment" => {
                empty(v)?;
                let plan = plan::compute(self.store_mut()?)?;
                let summary = plan.summary();
                self.remember(Pending::Deployment(plan), summary)
            }
            "inspectGameTarget" => {
                input!(v,game_root_ref:String);
                game::inspect_target(self.store()?, self.source(&game_root_ref, "gameRoot")?)
            }
            "previewArsenalAdoption" => {
                input!(v,migration_preview_ref:String,migration_digest:String,profile_id:String);
                let (pending, _) = self
                    .take(&json!({"previewRef":migration_preview_ref,"digest":migration_digest}))?;
                let Pending::Migration(migration, sources) = pending else {
                    bail!("REF_MISMATCH 请先核对 Arsenal 上次部署的来源");
                };
                let (preview, view) =
                    game::adoption::preview(self.store_mut()?, migration, profile_id)?;
                self.remember(Pending::Adoption(Box::new(preview), sources), view)
            }
            "previewArsenalHandoff" => {
                empty(v)?;
                let (handoff, view) = game::adoption::preview_handoff(self.store()?)?;
                self.remember(Pending::Handoff(handoff), view)
            }
            "previewGameDeployment" => {
                input!(v,operation:String,copy_only:Option<bool>);
                let op = match operation.as_str() {
                    "apply" => Operation::Apply,
                    "purge" => Operation::Purge,
                    "restoreOrigin" => Operation::RestoreOrigin,
                    _ => bail!("BAD_INPUT 不支持的部署操作"),
                };
                let plan = game::preview_plan(self.store_mut()?, op, copy_only.unwrap_or(false))?;
                let view = plan.summary();
                self.remember(Pending::GameDeployment(Box::new(plan)), view)
            }
            "makePlan" => {
                input!(v,export_parent_ref:String,name:String);
                let parent = self.source(&export_parent_ref, "exportParent")?;
                let d = plan::destination(self.store()?, parent, &name)?;
                let p = plan::compute(self.store_mut()?)?;
                let mut summary = p.summary();
                summary["name"] = json!(d.name);
                summary["contentDigest"] = json!(model::digest(&p)?);
                self.remember(Pending::Export(p, d, export_parent_ref), summary)
            }
            "listActions" => {
                input!(v,preview_ref:String,offset:usize);
                let p = self
                    .preview
                    .as_ref()
                    .filter(|p| p.id == preview_ref && p.rev == self.rev())
                    .context("PREVIEW_STALE 请重新预览")?;
                let plan = match &p.pending {
                    Pending::Export(plan, _, parent) => {
                        self.checked_grant(parent)?;
                        plan
                    }
                    Pending::Deployment(plan) => plan,
                    Pending::GameDeployment(plan) => return Ok(plan.files(offset)),
                    _ => bail!("REF_MISMATCH 请选择文件清单"),
                };
                Ok(
                    json!({"total":plan.actions.len(),"items":plan.actions.iter().skip(offset).take(200).collect::<Vec<_>>()}),
                )
            }
            "listGameDeploymentChanges" => {
                input!(v,preview_ref:String,offset:usize);
                let active = self
                    .preview
                    .as_ref()
                    .filter(|p| p.id == preview_ref && p.rev == self.rev())
                    .context("PREVIEW_STALE 请重新预览")?;
                let Pending::GameDeployment(plan) = &active.pending else {
                    bail!("REF_MISMATCH 请选择游戏部署预览");
                };
                Ok(plan.changed_files(offset))
            }
            _ => bail!("UNSUPPORTED_METHOD 此版本尚不支持此操作"),
        }
    }

    #[cfg(windows)]
    fn settings_write_grant(&self, source: &str) -> Result<&crate::settings::live::Grant> {
        self.settings_edits
            .get(source)
            .context("SETTINGS_READ_ONLY 请在桌面核对该文件并确认编辑授权")
    }

    fn write(
        &mut self,
        method: &str,
        v: &Value,
        key: &str,
        intent: &str,
        progress: Option<&DeploymentProgress>,
    ) -> Result<Value> {
        let mut state = self.store()?.state.clone();
        let mut new = vec![];
        let mut removals = vec![];
        let mut settings_build = None;
        let fresh;
        let result = match method {
            "bindGameTarget" => {
                input!(v,game_root_ref:String,digest:String);
                return game::bind_target(
                    self.store()?,
                    self.source(&game_root_ref, "gameRoot")?,
                    &digest,
                    key,
                    intent,
                );
            }
            "commitGameDeployment" => {
                let (pending, _) = self.take(v)?;
                let Pending::GameDeployment(preview) = pending else {
                    bail!("REF_MISMATCH 请选择游戏部署预览");
                };
                return game::commit_plan(self.store_mut()?, *preview, key, intent, progress);
            }
            "recoverGameDeployment" => {
                empty(v)?;
                return game::recover_target(self.store()?, key, intent, progress);
            }
            "releaseGameTarget" => {
                empty(v)?;
                return game::release::run(self.store()?, key, intent);
            }
            "commitArsenalAdoption" => {
                let (pending, _) = self.take(v)?;
                let Pending::Adoption(preview, _) = pending else {
                    bail!("REF_MISMATCH 请选择 Arsenal 部署接续预览");
                };
                return game::adoption::commit(self.store_mut()?, *preview, key, intent);
            }
            "commitArsenalHandoff" => {
                let (pending, _) = self.take(v)?;
                let Pending::Handoff(preview) = pending else {
                    bail!("REF_MISMATCH 请选择 Arsenal 交还预览");
                };
                return game::adoption::commit_handoff(self.store()?, preview, key, intent);
            }
            "commitMigration" => {
                input!(v,preview_ref:String,digest:String,resolutions:std::collections::BTreeMap<String,String>);
                let (pending, _) = self.take(&json!({"previewRef":preview_ref,"digest":digest}))?;
                let Pending::Migration(migration, _) = pending else {
                    bail!("REF_MISMATCH 请选择迁移预览")
                };
                return crate::arsenal::commit(
                    self.store_mut()?,
                    *migration,
                    resolutions,
                    key,
                    intent,
                );
            }
            "reviewMigration" => {
                input!(v,profile_id:String,digest:String);
                ensure!(
                    state.active == profile_id
                        && crate::arsenal::review_digest(self.store()?, &profile_id)? == digest,
                    "PREVIEW_STALE 迁移内容已变化，请重新查看"
                );
                state.current_mut()?.reviewed = Some(digest);
                json!({})
            }
            "createProfile" => {
                input!(v,name:String,copy_from_id:Option<String>);
                let pid = state.add(&name, copy_from_id.as_deref())?;
                state.active = pid.clone();
                json!({"profileId":pid})
            }
            "selectProfile" => {
                input!(v,profile_id:String);
                state.target(&profile_id)?;
                state.active = profile_id;
                json!({})
            }
            "renameProfile" => {
                input!(v,profile_id:String,name:String);
                state.rename(&profile_id, &name)?;
                json!({})
            }
            "deleteProfile" => {
                input!(v,profile_id:String,confirmed_name:String);
                state.delete(&profile_id, &confirmed_name)?;
                json!({})
            }
            "editMetadata" => {
                input!(v,mod_id:String,display_name:String);
                state.work_mut(&mod_id)?.name = model::label(&display_name)?;
                json!({})
            }
            "editUpdatePreferences" => {
                input!(v,check_prerelease:bool,check_on_startup:Option<bool>,auto_download:Option<bool>);
                let check = check_on_startup.unwrap_or(state.check_on_startup);
                let download = auto_download.unwrap_or(state.auto_download);
                if state.check_prerelease == check_prerelease
                    && state.check_on_startup == check
                    && state.auto_download == download
                {
                    return self
                        .store()?
                        .save_unchanged(key, intent, json!({"changed":false}));
                }
                state.check_prerelease = check_prerelease;
                state.check_on_startup = check;
                state.auto_download = download;
                json!({"changed":true})
            }
            "editUpdateSource" => {
                input!(v,mod_id:String,build_id:String,github:String,nexus:String,version:String);
                let sources = crate::updates::Sources::parse(&github, &nexus)?;
                let version = version.trim().to_owned();
                ensure!(
                    crate::updates::valid_version(&version),
                    "BAD_INPUT 本地版本须为 80 个以内的可见字符"
                );
                let work = state.work_mut(&mod_id)?;
                ensure!(
                    work.selected.build_id == build_id,
                    "PREVIEW_STALE 所选版本已经变化"
                );
                if !crate::updates::save(work, sources, version) {
                    return Ok(json!({"changed":false}));
                }
                json!({"changed":true})
            }
            "verifyOutput" => {
                input!(v,receipt_id:String,export_parent_ref:String);
                let parent = self.source(&export_parent_ref, "exportParent")?;
                return crate::publication::resolve(
                    self.store()?,
                    &receipt_id,
                    Some(parent),
                    key,
                    intent,
                );
            }
            "dismissOutput" => {
                input!(v,receipt_id:String);
                return crate::publication::resolve(self.store()?, &receipt_id, None, key, intent);
            }
            "saveSettingsCopy" => {
                input!(v,settings_root_ref:String,id:String,digest:String,edits:std::collections::BTreeMap<String,String>,export_parent_ref:String);
                ensure!(!edits.is_empty(), "EMPTY_SELECTION 还没有修改任何字段");
                let origin = self.source(&settings_root_ref, "modSettingsRoot")?;
                let parent = self.source(&export_parent_ref, "exportParent")?;
                ensure!(
                    !fsx::overlap(origin, parent) && !fsx::game_like(parent),
                    "BAD_TARGET 请选择游戏和配置目录以外的空位置"
                );
                let filename = format!("{id}_settings.txt");
                ensure!(
                    Path::new(&filename).file_name().and_then(|s| s.to_str())
                        == Some(filename.as_str())
                        && !filename.contains([':', '/', '\\']),
                    "BAD_PATH 名称不安全"
                );
                let d = plan::destination(self.store()?, parent, &filename)?;
                let bytes = crate::settings::render(origin, &id, &digest, &edits)?;
                return crate::publication::publish(
                    self.store()?,
                    &d,
                    key,
                    intent,
                    crate::publication::Content::Settings {
                        bytes: &bytes,
                        count: edits.len(),
                    },
                );
            }
            _ => {
                let (pending, _) = self.take(v)?;
                match (method, pending) {
                    ("commitImport", Pending::Import(choice, _)) => {
                        let scan = self
                            .scan
                            .take()
                            .context("PREVIEW_STALE 请重新读取模组包")?
                            .scan;
                        let source = scan.source.clone();
                        let expected = scan.fingerprint.clone();
                        drop(scan);
                        fresh = self
                            .store()?
                            .scan(&source)
                            .context("SOURCE_CHANGED 文件已变化或不可用，请重新选择")?;
                        ensure!(
                            fresh.fingerprint == expected,
                            "SOURCE_CHANGED 预览后的文件已变化，请重新查看"
                        );
                        let (mid, bid, added) = store::insert_scan(
                            &mut state,
                            self.store()?,
                            &mut new,
                            &fresh,
                            &choice.options,
                            choice.independent,
                        )?;
                        if choice.enable {
                            state.current_mut()?.set(&mid, true);
                        }
                        if !added {
                            settings_build = Some((bid.clone(), &fresh.package));
                        }
                        self.store()?.materialize(&[&fresh])?;
                        json!({"modId":mid,"buildId":bid,"added":added})
                    }
                    ("commitEdits", Pending::Edit(pid, edits)) => {
                        state.edit(&pid, &edits)?;
                        json!({})
                    }
                    ("commitModSelection", Pending::Selection(mid, selection)) => {
                        state.work_mut(&mid)?.selected = selection;
                        json!({})
                    }
                    ("commitLoader", Pending::Loader(mid, options)) => {
                        if let (Some(key), Some(opts)) = (&mid, options) {
                            state.work_mut(key)?.selected.options = opts;
                        }
                        state.loader = mid;
                        json!({})
                    }
                    ("removeBuilds", Pending::Remove(mid, bid)) => {
                        let work = state.work_mut(&mid)?;
                        work.builds.retain(|id| id != &bid);
                        work.arsenal_sources.retain(|record| record.build_id != bid);
                        if let Some(settings) = &mut work.update_settings {
                            settings.versions.remove(&bid);
                        }
                        state.works.retain(|w| !w.builds.is_empty());
                        removals.push(bid);
                        json!({})
                    }
                    ("applyPlan", Pending::Export(p, d, _)) => {
                        ensure!(
                            model::digest(&p)?
                                == model::digest(&plan::compute(self.store_mut()?)?)?,
                            "PREVIEW_STALE 导出内容变化，请重新预览"
                        );
                        return plan::export(self.store()?, &p, &d, key, intent);
                    }
                    _ => bail!("REF_MISMATCH 操作与预览不一致"),
                }
            }
        };
        self.store_mut()?.save_with_settings(
            Save {
                key,
                intent,
                state,
                result,
                builds: new,
                migration: None,
                remove_builds: removals,
            },
            settings_build
                .as_ref()
                .map(|(id, package)| (id.as_str(), *package)),
        )
    }
}

fn discover(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) -> Result<()> {
    if depth > 2 {
        return Ok(());
    }
    let mut entries = vec![];
    for e in fs::read_dir(dir)? {
        ensure!(entries.len() < 5000, "LIMIT 候选过多，请选择更具体的目录");
        let path = e?.path();
        if !fsx::link(&fs::symlink_metadata(&path)?)
            && !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
        {
            entries.push(path);
        }
    }
    entries.sort();
    let title = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_lowercase()
    };
    if entries
        .iter()
        .any(|p| p.is_file() && title(p).contains(".patch_"))
    {
        out.push(dir.to_owned());
        return Ok(());
    }
    let archives = entries
        .iter()
        .filter(|p| {
            p.is_file()
                && ["rar", "7z", "zip"].contains(
                    &p.extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .as_str(),
                )
        })
        .collect::<Vec<_>>();
    for p in &archives {
        out.push((*p).clone())
    }
    for child in &entries {
        if child.is_dir() && !fsx::game_like(child) {
            if child.join("manifest.json").is_file() {
                out.push(child.to_owned())
            } else if archives.is_empty()
                || fs::read_dir(child)?
                    .take(200)
                    .filter_map(|r| r.ok())
                    .any(|e| {
                        ["zip", "7z", "rar"].contains(
                            &e.path()
                                .extension()
                                .and_then(|x| x.to_str())
                                .unwrap_or_default()
                                .to_lowercase()
                                .as_str(),
                        )
                    })
            {
                discover(child, out, depth + 1)?
            }
        }
        ensure!(
            out.len() <= 100,
            "LIMIT 单次最多列出 100 个包，请选择子目录"
        );
    }
    Ok(())
}
