use super::{backend, engine, steam, *};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::time::SystemTime;

pub(crate) mod adoption;
mod launch;
mod process;
pub(crate) use launch::launch;
#[cfg(windows)]
pub(crate) use process::require_closed as require_game_closed;
pub(crate) mod release;
mod summary;
#[cfg(windows)]
mod windows_verify;
pub(crate) use summary::comparison;
#[cfg(test)]
mod tests;

const SCOPE: &str = "DiveCrate game deployment v1";
const CONTROL: &str = ".divecrate-deploy";

#[derive(Debug, PartialEq, Eq, Serialize)]
struct FileEvidence {
    path: PathBuf,
    identity: Key,
    bytes: u64,
    changed: SystemTime,
}

impl FileEvidence {
    fn read(path: PathBuf) -> Result<Self> {
        let file = fsx::plain(&path, true)?;
        let meta = file.metadata()?;
        ensure!(meta.len() != 0, "BAD_GAME_TARGET 文件为空");
        Ok(Self {
            path,
            identity: fsx::file_id(&file)?.into(),
            bytes: meta.len(),
            changed: meta.modified()?,
        })
    }

    fn verify(&self) -> Result<()> {
        let path = fsx::local_existing(&self.path, false)
            .context("GAME_CHANGED 已确认的安装文件不可用")?;
        ensure!(
            *self == Self::read(path)?,
            "GAME_CHANGED 游戏文件在确认后发生变化"
        );
        Ok(())
    }
}

#[derive(Serialize)]
struct Installation {
    root: PathBuf,
    root_key: Key,
    data_key: Key,
    files: Vec<FileEvidence>,
}

impl Installation {
    fn open(store: &Store, selected: &Path) -> Result<Self> {
        let selected = fsx::local_existing(selected, true)
            .context("BAD_GAME_TARGET 请选择本地磁盘上的游戏目录")?;
        let root = if equal_name(&selected, "data") || equal_name(&selected, "bin") {
            selected
                .parent()
                .context("BAD_GAME_TARGET 找不到游戏根目录")?
                .to_path_buf()
        } else {
            selected
        };
        let common = root
            .parent()
            .context("BAD_GAME_TARGET 找不到 Steam 安装位置")?;
        let steamapps = common
            .parent()
            .context("BAD_GAME_TARGET 找不到 Steam 安装位置")?;
        ensure!(
            equal_name(common, "common") && equal_name(steamapps, "steamapps"),
            "BAD_GAME_TARGET 请选择 Steam 库中《绝地潜兵 2》的安装目录"
        );
        ensure!(
            !fsx::overlap(&root, &store.root),
            "BAD_GAME_TARGET 游戏目录不能和 DiveCrate 资料库重叠"
        );
        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .context("BAD_GAME_TARGET 目录名不可识别")?;
        let manifest_path = steamapps.join(steam::MANIFEST);
        steam::verify_install_manifest(&manifest_path, name)?;
        let launcher = fsx::local_existing(&root.join("bin/helldivers2.exe"), false)
            .context("BAD_GAME_TARGET 缺少游戏程序 bin/helldivers2.exe")?;
        let mut magic = [0; 2];
        fsx::plain(&launcher, true)?.read_exact(&mut magic)?;
        ensure!(&magic == b"MZ", "BAD_GAME_TARGET 游戏程序文件无法识别");
        let data = fsx::local_existing(&root.join("data"), true)
            .context("BAD_GAME_TARGET 缺少正常的游戏 data 目录")?;
        let root_key = backend::dir_key(&root)?;
        let data_key = backend::dir_key(&data)?;
        ensure!(
            root_key.volume == data_key.volume && backend::same_mount(&root, &data)?,
            "BAD_GAME_TARGET 游戏目录与 data 不在同一可安全暂存的位置"
        );
        let manifest = fsx::local_existing(&manifest_path, false)
            .context("BAD_GAME_TARGET Steam 清单不可用")?;
        let mut files = vec![FileEvidence::read(manifest)?, FileEvidence::read(launcher)?];
        files.extend(base_game_files(&data)?);
        Ok(Self {
            root,
            root_key,
            data_key,
            files,
        })
    }

    fn evidence(&self) -> Result<String> {
        model::digest(self)
    }
}

fn equal_name(path: &Path, name: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|part| part.eq_ignore_ascii_case(name))
}

fn base_game_files(data: &Path) -> Result<Vec<FileEvidence>> {
    let index = data.join("bundles.nxa");
    if let Some(index) = fsx::local_existing(&index, false) {
        let first = fsx::local_existing(&data.join("bundles.00.nxa"), false)
            .context("BAD_GAME_TARGET 游戏数据不完整，缺少 bundles.00.nxa")?;
        return Ok(vec![FileEvidence::read(index)?, FileEvidence::read(first)?]);
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(data)?.take(4096) {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            names.push(entry.path());
        }
    }
    names.sort();
    names
        .into_iter()
        .filter_map(|path| fsx::local_existing(&path, false))
        .find_map(|path| FileEvidence::read(path).ok())
        .map(|archive| vec![archive])
        .context("BAD_GAME_TARGET 未找到可核验的游戏基础归档")
}

struct StoredTarget {
    id: String,
    root: PathBuf,
    record: Record,
}

fn stored(store: &Store) -> Result<Option<StoredTarget>> {
    stored_at(store, None)
}

fn stored_at(store: &Store, root: Option<&Path>) -> Result<Option<StoredTarget>> {
    let present: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='game_deploy_target')",
        [],
        |row| row.get(0),
    )?;
    if !present {
        return Ok(None);
    }
    let row: Option<(String, String, String)> = store
        .conn
        .query_row(
            "SELECT id,root,record FROM game_deploy_target
             WHERE (?1 IS NULL AND selected=1) OR root=?1",
            [root.and_then(Path::to_str)],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(id, root, record)| {
        ensure!(
            uuid::Uuid::parse_str(&id).is_ok_and(|uuid| uuid.to_string() == id),
            "CORRUPT_RECEIPT 游戏目标编号无效"
        );
        Ok(StoredTarget {
            id,
            root: PathBuf::from(root),
            record: serde_json::from_str(&record)?,
        })
    })
    .transpose()
}

pub(crate) fn status(store: &Store) -> Result<Value> {
    let Some(target) = stored(store)? else {
        return Ok(Value::Null);
    };
    let active = target.record.active.as_ref();
    Ok(json!({
        "location": fsx::display(&target.root),
        "managed": active.map_or(0, |receipt| receipt.files.len()),
        "pending": target.record.pending.is_some(),
        "releasing": target.record.releasing.is_some(),
        "adopted": target.record.origin.is_some(),
        "handoffPending": target.record.handoff_pending,
        "originalsRestored": adoption::originals_restored(&target.record),
        "canAdopt": target.record.active.is_none() && target.record.origin.is_none()
            && target.record.pending.is_none() && target.record.releasing.is_none(),
    }))
}

pub(crate) fn protect_build(store: &Store, build: &str) -> Result<()> {
    if let Some(target) = stored(store)? {
        ensure!(
            target.record.pending.is_none(),
            "RECOVERY_REQUIRED 请先处理未结束的部署"
        );
        ensure!(
            !target
                .record
                .origin
                .as_ref()
                .is_some_and(|origin| origin.files.values().any(|file| file.build == build)),
            "IN_USE 这个版本仍用于还原 Arsenal 接手前的文件"
        );
        ensure!(
            !target.record.active.as_ref().is_some_and(|receipt| receipt
                .files
                .values()
                .any(|file| file.wanted.build == build)),
            "IN_USE 此版本仍部署在游戏中，请清除部署或应用新版后再移除"
        );
    }
    Ok(())
}

pub(crate) fn pending_request(store: &Store, key: &str) -> Result<bool> {
    Ok(stored(store)?.is_some_and(|target| {
        target
            .record
            .handoff_request
            .is_some_and(|request| request.key == key)
            || target
                .record
                .pending
                .and_then(|journal| journal.request)
                .is_some_and(|request| request.key == key)
    }))
}

pub(crate) fn inspect_target(store: &Store, selected: &Path) -> Result<Value> {
    let install = Installation::open(store, selected)?;
    Ok(json!({"location":fsx::display(&install.root),"digest":install.evidence()?}))
}

pub(crate) fn bind_target(
    store: &Store,
    selected: &Path,
    digest: &str,
    key: &str,
    intent: &str,
) -> Result<Value> {
    store.check()?;
    let install = Installation::open(store, selected)?;
    ensure!(
        install.evidence()? == digest,
        "STALE_PLAN 所选安装在预览后发生变化"
    );
    let existing = stored(store)?;
    let same = existing
        .as_ref()
        .is_some_and(|old| old.root == install.root);
    if let Some(old) = &existing
        && !same
    {
        ensure!(
            old.record.pending.is_none()
                && old.record.releasing.is_none()
                && old.record.origin.is_none()
                && old
                    .record
                    .active
                    .as_ref()
                    .is_none_or(|receipt| receipt.files.is_empty()),
            "IN_USE 请先清除原游戏目录中由 DiveCrate 部署的文件"
        );
    }
    let previous = stored_at(store, Some(&install.root))?;
    if let Some(previous) = &previous {
        let target = Game {
            id: previous.id.clone(),
            evidence: install.evidence()?,
            installation: Installation::open(store, &install.root)?,
        };
        target.verify(store, &previous.record)?;
    } else {
        ensure!(
            !backend::is_present(&install.root.join(CONTROL))?,
            "FOREIGN_TARGET 安装里已有部署工作目录，请使用原资料库核对"
        );
    }
    let result = json!({"location":fsx::display(&install.root)});
    let tx = store.conn.unchecked_transaction()?;
    if !same {
        let record = Record {
            library_root: backend::dir_key(&store.root)?,
            game_root: install.root_key,
            data: install.data_key,
            layout: None,
            active: None,
            pending: None,
            releasing: None,
            origin: None,
            handoff_pending: false,
            handoff_request: None,
        };
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS game_deploy_target(
            id TEXT PRIMARY KEY, root TEXT NOT NULL UNIQUE, record TEXT NOT NULL,
            selected INTEGER NOT NULL CHECK(selected IN (0,1)));
            CREATE UNIQUE INDEX IF NOT EXISTS selected_game_deploy_target
            ON game_deploy_target(selected) WHERE selected=1;",
        )?;
        tx.execute(
            "UPDATE game_deploy_target SET selected=0 WHERE selected=1",
            [],
        )?;
        if let Some(previous) = previous {
            tx.execute(
                "UPDATE game_deploy_target SET selected=1 WHERE id=?1",
                [previous.id],
            )?;
        } else {
            tx.execute(
                "INSERT INTO game_deploy_target VALUES(?1,?2,?3,1)",
                params![
                    model::id(),
                    install.root.to_str(),
                    serde_json::to_string(&record)?
                ],
            )?;
        }
    }
    remember_request(&tx, store.state.rev, key, intent, &result)?;
    tx.commit()?;
    Ok(result)
}

fn remember_request(
    connection: &rusqlite::Connection,
    rev: u64,
    key: &str,
    intent: &str,
    result: &Value,
) -> Result<()> {
    connection.execute(
        "INSERT INTO requests VALUES(?1,?2,?3,?4)",
        params![key, intent, rev, serde_json::to_string(result)?],
    )?;
    Ok(())
}

struct Game {
    id: String,
    installation: Installation,
    evidence: String,
}

impl Game {
    fn open(store: &Store) -> Result<Self> {
        let selected = stored(store)?.context("NEED_GAME_TARGET 请先选择游戏目录")?;
        let game = Self::from_selected(store, &selected)?;
        game.verify(store, &selected.record)?;
        Ok(game)
    }

    fn from_selected(store: &Store, selected: &StoredTarget) -> Result<Self> {
        let installation = Installation::open(store, &selected.root)?;
        let evidence = installation.evidence()?;
        Ok(Self {
            id: selected.id.clone(),
            installation,
            evidence,
        })
    }

    fn work(&self) -> PathBuf {
        self.root().join(CONTROL)
    }

    fn marker_text(&self, store: &Store) -> String {
        format!("{SCOPE}\n{}\n{}\n", store.state.id, self.id)
    }

    fn inspect_layout(&self, store: &Store) -> Result<Layout> {
        self.inspect_layout_at(store, &self.work())
    }

    fn inspect_layout_at(&self, store: &Store, work: &Path) -> Result<Layout> {
        let work =
            fsx::local_existing(work, true).context("TARGET_CHANGED 游戏中的部署工作目录不可用")?;
        let marker = fsx::local_existing(&work.join("owner"), false)
            .context("FOREIGN_TARGET 部署工作目录没有可核验的所有权")?;
        let owner = fsx::plain(&marker, true)?;
        let marker_key = fsx::file_id(&owner)?.into();
        let mut text = String::new();
        owner.take(256).read_to_string(&mut text)?;
        ensure!(
            text == self.marker_text(store),
            "FOREIGN_TARGET 此安装已绑定其他 DiveCrate 资料库"
        );
        let lock = fsx::local_existing(&work.join("target.lock"), false)
            .context("TARGET_CHANGED 游戏部署锁不可用")?;
        Ok(Layout {
            anchor: backend::dir_key(&work)?,
            marker: marker_key,
            lock: backend::file_key(&lock)?,
            stage: backend::dir_key(&work.join("stage"))?,
            undo: backend::dir_key(&work.join("undo"))?,
        })
    }

    fn verify_installation(&self, store: &Store, record: &Record) -> Result<()> {
        store.check()?;
        let root =
            fsx::local_existing(self.root(), true).context("GAME_CHANGED 游戏目录不可安全访问")?;
        let data = fsx::local_existing(&self.data(), true)
            .context("GAME_CHANGED 游戏 data 不可安全访问")?;
        ensure!(
            backend::dir_key(&store.root)? == record.library_root
                && backend::dir_key(&root)? == record.game_root
                && backend::dir_key(&data)? == record.data
                && !fsx::overlap(&root, &store.root),
            "TARGET_CHANGED 游戏或资料库的目录身份发生变化"
        );
        for file in &self.installation.files {
            file.verify()?;
        }
        Ok(())
    }

    fn initialize(
        &self,
        store: &Store,
        record: &mut Record,
        guard: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        ensure!(
            record.layout.is_none() && record.pending.is_none() && record.active.is_none(),
            "CORRUPT_RECEIPT 部署工作区记录不一致"
        );
        guard()?;
        self.verify(store, record)?;
        if !backend::is_present(&self.work())? {
            let temporary = tempfile::Builder::new()
                .prefix(".divecrate-prepare-")
                .tempdir_in(self.root())?;
            for name in ["stage", "undo"] {
                fs::create_dir(temporary.path().join(name))?;
            }
            let mut marker = File::create_new(temporary.path().join("owner"))?;
            marker.write_all(self.marker_text(store).as_bytes())?;
            marker.sync_all()?;
            drop(marker);
            File::create_new(temporary.path().join("target.lock"))?.sync_all()?;
            backend::sync_dir(temporary.path())?;
            self.verify(store, record)?;
            guard()?;
            fsx::publish_new(temporary.path(), &self.work())?;
            backend::sync_dir(self.root())?;
        }
        record.layout = Some(self.inspect_layout(store)?);
        let _lock = self.lock(record)?;
        backend::require_empty(&self.stage())?;
        backend::require_empty(&self.undo())?;
        self.save(store, record)
    }
}

impl Target for Game {
    fn id(&self) -> &str {
        &self.id
    }
    fn scope(&self) -> &'static str {
        SCOPE
    }
    fn evidence(&self) -> &str {
        &self.evidence
    }
    fn root(&self) -> &Path {
        &self.installation.root
    }
    fn data(&self) -> PathBuf {
        self.root().join("data")
    }
    fn stage(&self) -> PathBuf {
        self.work().join("stage")
    }
    fn undo(&self) -> PathBuf {
        self.work().join("undo")
    }

    fn verify(&self, store: &Store, record: &Record) -> Result<()> {
        ensure!(
            record.releasing.is_none(),
            "DETACH_REQUIRED 请先完成解除游戏目录关联"
        );
        #[cfg(windows)]
        if let Some(known) = &record.layout {
            if windows_verify::verified(self, store, record, known)? {
                return Ok(());
            }
        }
        self.verify_installation(store, record)?;
        if let Some(known) = &record.layout {
            let actual = self.inspect_layout(store)?;
            ensure!(
                known.anchor == actual.anchor
                    && known.marker == actual.marker
                    && known.lock == actual.lock
                    && known.stage == actual.stage
                    && known.undo == actual.undo
                    && known.stage.volume == record.data.volume
                    && known.undo.volume == record.data.volume
                    && backend::same_mount(&self.stage(), &self.data())?
                    && backend::same_mount(&self.undo(), &self.data())?,
                "TARGET_CHANGED 部署暂存目录或锁身份有变化"
            );
        } else if backend::is_present(&self.work())? {
            // A prior process may have published the empty, owned scope directory
            // just before it recorded the identities in the library.
            self.inspect_layout(store)?;
            backend::require_empty(&self.stage())?;
            backend::require_empty(&self.undo())?;
        }
        Ok(())
    }

    fn lock(&self, record: &Record) -> Result<fsx::ExclusiveFileLock> {
        let layout = record
            .layout
            .as_ref()
            .context("TARGET_CHANGED 部署工作目录尚未准备")?;
        let lock = fsx::plain(&self.work().join("target.lock"), true)?;
        ensure!(
            Key::from(fsx::file_id(&lock)?) == layout.lock,
            "TARGET_CHANGED 游戏部署锁已变化"
        );
        fsx::ExclusiveFileLock::try_acquire(lock).context("TARGET_BUSY 另一项部署正在操作此目录")
    }

    fn load(&self, store: &Store) -> Result<Record> {
        let state = stored(store)?.context("TARGET_CHANGED 找不到已确认的游戏目标")?;
        ensure!(
            state.id == self.id && state.root == self.root(),
            "TARGET_CHANGED 游戏目标已经更换"
        );
        self.verify(store, &state.record)?;
        Ok(state.record)
    }

    fn save(&self, store: &Store, record: &Record) -> Result<()> {
        self.verify(store, record)?;
        let current = record.pending.as_ref().and_then(|journal| {
            record
                .active
                .as_ref()
                .filter(|r| r.id == journal.operation)
                .and_then(|r| {
                    journal
                        .request
                        .as_ref()
                        .map(|request| (r.id.clone(), request.clone(), journal.stats))
                })
        });
        let prior = if record.pending.is_none() {
            stored(store)?.and_then(|old| {
                let journal = old.record.pending?;
                old.record
                    .active
                    .filter(|r| r.id == journal.operation)
                    .and_then(|r| Some((r.id, journal.request?, journal.stats)))
            })
        } else {
            None
        };
        let tx = store.conn.unchecked_transaction()?;
        ensure!(
            tx.execute(
                "UPDATE game_deploy_target SET record=?1 WHERE selected=1 AND id=?2 AND root=?3",
                params![
                    serde_json::to_string(record)?,
                    self.id,
                    self.root().to_str()
                ],
            )? == 1,
            "TARGET_CHANGED 无法确认游戏目标的回执"
        );
        if let Some((receipt, request, stats)) = current.or(prior) {
            let result = outcome_value(Outcome {
                receipt: Some(receipt),
                no_op: false,
                cleanup_pending: record.pending.is_some(),
                stats,
            });
            ensure!(tx.execute(
                "INSERT INTO requests VALUES(?1,?2,?3,?4) ON CONFLICT(key) DO UPDATE SET result=excluded.result
                 WHERE requests.intent=excluded.intent AND requests.rev=excluded.rev",
                params![request.key, request.intent, request.revision, serde_json::to_string(&result)?],
            )? == 1, "KEY_REUSED 部署回执的请求号已用于其他操作");
        }
        tx.commit()?;
        Ok(())
    }
}

pub(crate) struct GamePreview {
    plan: Preview,
    summary: Value,
}

impl GamePreview {
    pub(crate) fn summary(&self) -> Value {
        self.summary.clone()
    }

    pub(crate) fn files(&self, offset: usize) -> Value {
        self.file_list(offset, false)
    }

    pub(crate) fn changed_files(&self, offset: usize) -> Value {
        self.file_list(offset, true)
    }

    fn file_list(&self, offset: usize, changed_only: bool) -> Value {
        let rows = self
            .plan
            .desired
            .iter()
            .map(|(name, wanted)| {
                let change = match self.plan.existing.get(name) {
                    Some(old) if same_payload(old, wanted) => "keep",
                    Some(_) => "replace",
                    None => "create",
                };
                let record_update = self
                    .plan
                    .existing
                    .get(name)
                    .is_some_and(|old| change == "keep" && old.wanted != *wanted);
                (name, change, wanted, record_update)
            })
            .chain(self.plan.existing.iter().filter_map(|(name, owned)| {
                (!self.plan.desired.contains_key(name)).then_some((
                    name,
                    "remove",
                    &owned.wanted,
                    false,
                ))
            }))
            .filter(|(_, operation, _, record_update)| {
                !changed_only || *operation != "keep" || *record_update
            });
        let stats = self.plan.stats;
        let total = if changed_only {
            stats.create + stats.replace + stats.remove + stats.record_updates
        } else {
            self.plan.desired.len() + stats.remove
        };
        json!({"total": total,
            "items": rows.skip(offset).take(200).map(|(name, operation, wanted, update)| json!({
                "output": name,
                "source": wanted.path_in_build,
                "buildId": wanted.build,
                "operation": operation,
                "recordUpdate": update,
                "mode": match wanted.mode { Mode::Link => "hardLink", Mode::Copy => "copy" },
            })).collect::<Vec<_>>()})
    }
}

pub(crate) fn preview_plan(
    store: &mut Store,
    operation: Operation,
    copy_only: bool,
) -> Result<GamePreview> {
    prepare_preview(store, operation, copy_only, &mut process::require_closed)
}

fn prepare_preview(
    store: &mut Store,
    operation: Operation,
    copy_only: bool,
    guard: &mut dyn FnMut() -> Result<()>,
) -> Result<GamePreview> {
    let target = Game::open(store)?;
    guard()?;
    let (profile, analysis) = if operation == Operation::Apply {
        let analysis = plan::compute(store)?;
        ensure!(!analysis.blocked(), "BLOCKED 请先处理当前预设的兼容性问题");
        (analysis.profile_name.clone(), analysis.summary())
    } else {
        (String::new(), Value::Null)
    };
    let plan = preview(
        store,
        &target,
        operation,
        Policy {
            confirmed_copy: (copy_only && operation == Operation::Apply)
                .then_some(CopyReason::ConfirmedCapability),
            ..Policy::default()
        },
    )?;
    let available = backend::available(&target.data())?;
    let groups = summary::preview_groups(store, &plan);
    let summary = json!({
        "location": fsx::display(target.root()),
        "profileName": plan.profile.as_ref().map_or(profile.as_str(), |p| p.name.as_str()),
        "analysis": analysis,
        "operation": match operation { Operation::Apply => "apply", Operation::Purge => "purge", Operation::RestoreOrigin => "restoreOrigin" },
        "stats": plan.stats,
        "reasons": plan.reasons,
        "availableBytes": available,
        "copyOnly": copy_only,
        "groups": groups,
    });
    Ok(GamePreview { plan, summary })
}

pub(crate) fn commit_plan(
    store: &mut Store,
    preview: GamePreview,
    key: &str,
    intent: &str,
    progress: Option<&progress::DeploymentProgress>,
) -> Result<Value> {
    let mut reporter = progress.map(|sink| sink.report(Some(&preview.plan.stats)));
    let request = DeploymentRequest {
        key: key.to_owned(),
        intent: intent.to_owned(),
        revision: store.state.rev,
    };
    let result = commit_request(
        store,
        preview,
        Some(request),
        &mut process::require_closed,
        &mut |point| {
            if let Some(reporter) = &mut reporter {
                reporter.update(point);
            }
            Ok(())
        },
    )?;
    if result["noOp"] == true {
        remember_request(&store.conn, store.state.rev, key, intent, &result)?;
    }
    Ok(result)
}

#[cfg(test)]
fn commit(
    store: &mut Store,
    preview: GamePreview,
    guard: &mut dyn FnMut() -> Result<()>,
    hook: Hook<'_>,
) -> Result<Value> {
    commit_request(store, preview, None, guard, hook)
}

fn commit_request(
    store: &mut Store,
    preview: GamePreview,
    request: Option<DeploymentRequest>,
    guard: &mut dyn FnMut() -> Result<()>,
    hook: Hook<'_>,
) -> Result<Value> {
    let target = Game::open(store)?;
    guard()?;
    let mut record = target.load(store)?;
    if record.layout.is_none() {
        let fresh = engine::preflight(store, &target, &record, &preview.plan)?;
        if fresh.desired.is_empty() {
            return Ok(outcome_value(Outcome {
                receipt: None,
                no_op: true,
                cleanup_pending: false,
                stats: fresh.stats,
            }));
        }
        target.initialize(store, &mut record, guard)?;
    }
    guard()?;
    let outcome = engine::apply_request(store, &target, preview.plan, request, &mut |point| {
        guard()?;
        hook(point)
    })?;
    Ok(outcome_value(outcome))
}

fn outcome_value(outcome: Outcome) -> Value {
    json!({"receiptId":outcome.receipt,"noOp":outcome.no_op,"cleanupPending":outcome.cleanup_pending,"stats":outcome.stats})
}

pub(crate) fn recover_target(
    store: &Store,
    key: &str,
    intent: &str,
    progress: Option<&progress::DeploymentProgress>,
) -> Result<Value> {
    let mut reporter = progress.map(|sink| sink.report(None));
    let result = recover(store, &mut process::require_closed, &mut |point| {
        if let Some(reporter) = &mut reporter {
            reporter.update(point);
        }
        Ok(())
    })?;
    remember_request(&store.conn, store.state.rev, key, intent, &result)?;
    Ok(result)
}

fn recover(store: &Store, guard: &mut dyn FnMut() -> Result<()>, hook: Hook<'_>) -> Result<Value> {
    let target = Game::open(store)?;
    let record = target.load(store)?;
    if record.pending.is_none() {
        return Ok(json!({"state":"idle"}));
    }
    guard()?;
    let result = engine::recover(store, &target, &mut |point| {
        guard()?;
        hook(point)
    })?;
    Ok(json!({"state":match result {
        engine::Recovery::Idle => "idle",
        engine::Recovery::RolledBack => "rolledBack",
        engine::Recovery::Committed => "committed",
    }}))
}
