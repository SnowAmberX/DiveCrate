//! One writer per portable directory. Commit the editable snapshot, builds and receipt together.
use crate::{
    fsx,
    model::{self, Options, Selection, State, Work},
    package::{self, Package},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::TempDir;

const DB: &str = "DiveCrate.sqlite3";
const LOCK: &str = "workspace.lock";
const SCHEMA:&str="
 PRAGMA application_id=1145262676;
 PRAGMA user_version=1;
 CREATE TABLE workspace (singleton INTEGER PRIMARY KEY CHECK(singleton=1),rev INTEGER NOT NULL,body TEXT NOT NULL);
 CREATE TABLE builds (id TEXT PRIMARY KEY, mod_id TEXT NOT NULL, digest TEXT NOT NULL, name TEXT NOT NULL,
    body TEXT NOT NULL, UNIQUE(mod_id,digest));
 CREATE TABLE objects (hash TEXT PRIMARY KEY CHECK(length(hash)=64),size INTEGER NOT NULL CHECK(size>=0));
 CREATE TABLE assets (build_id TEXT NOT NULL REFERENCES builds(id) ON DELETE CASCADE, path TEXT NOT NULL,
    hash TEXT NOT NULL REFERENCES objects(hash), PRIMARY KEY(build_id,path));
 CREATE TABLE requests (key TEXT PRIMARY KEY, intent TEXT NOT NULL, rev INTEGER NOT NULL, result TEXT NOT NULL);
 CREATE TABLE migrations (id TEXT PRIMARY KEY, fingerprint TEXT NOT NULL UNIQUE, receipt TEXT NOT NULL);
 CREATE TABLE exports (id TEXT PRIMARY KEY, fingerprint TEXT NOT NULL, summary TEXT NOT NULL);
 CREATE TABLE pending_publications (key TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, intent TEXT NOT NULL, body TEXT NOT NULL);
";
pub struct Store {
    pub root: PathBuf,
    root_id: fsx::Identity,
    blob_id: fsx::Identity,
    tmp_id: fsx::Identity,
    pub conn: Connection,
    pub state: State,
    cache: HashMap<String, Arc<Package>>,
    // Release the workspace lock only after the SQLite connection has closed.
    _lock: fsx::ExclusiveFileLock,
}

pub struct Scan {
    pub package: Package,
    pub fingerprint: String,
    pub source: PathBuf,
    _scratch: TempDir,
}
pub struct NewBuild<'a> {
    pub id: String,
    pub mod_id: String,
    pub scan: &'a Scan,
}
pub struct Save<'a> {
    pub key: &'a str,
    pub intent: &'a str,
    pub state: State,
    pub result: Value,
    pub builds: Vec<NewBuild<'a>>,
    pub migration: Option<(String, String, Value)>,
    pub remove_builds: Vec<String>,
}
impl Store {
    pub fn open(dir: &Path, create: bool) -> Result<Self> {
        ensure!(dir.is_absolute(), "BAD_PATH 请选择完整的文件夹路径");
        let program = fsx::directory(
            std::env::current_exe()?
                .parent()
                .context("BAD_PATH 程序目录不可用")?,
        )?;
        if !dir.try_exists()? {
            ensure!(
                create && dir.file_name().is_some(),
                "NOT_FOUND 没找到原来的资料库，请重新选择"
            );
            let parent = fsx::directory(dir.parent().context("BAD_PATH 不能使用磁盘根目录")?)?;
            ensure!(
                !fsx::game_like(dir) && !fsx::game_like(&parent),
                "FOREIGN_TARGET 不能将游戏目录当作资料库"
            );
            fs::create_dir(dir).context("NOT_WRITABLE 不能创建资料目录，请另选位置")?;
        }
        let root = fsx::directory(dir)?;
        // Existing portable workspaces predate the Runtime subdirectory.
        let legacy = !create
            && program.parent() == Some(root.as_path())
            && fsx::is_dir_id(&root.join("Runtime"), fsx::directory_id(&program)?).is_ok()
            && fsx::is_dir_id(
                &fsx::desktop_root()?.join("Data"),
                fsx::directory_id(&root)?,
            )
            .is_ok();
        ensure!(
            root.parent().is_some()
                && (legacy || !program.starts_with(&root))
                && !fsx::game_like(&root),
            "BAD_PATH 请另选空文件夹，不能使用游戏或程序目录本身"
        );
        let root_id = fsx::directory_id(&root)?;
        let index = root.join(DB);
        if create {
            ensure!(
                fs::read_dir(&root)?.next().is_none(),
                "NOT_EMPTY 新建资料库需要空文件夹，已有资料库请点「打开」"
            );
        } else {
            fsx::plain(&index, true).context("NOT_WORKSPACE 此处没有可用的 DiveCrate 资料库")?;
            fsx::plain(&root.join(LOCK), true).context("NOT_WORKSPACE 资料库缺少身份文件")?;
            for suffix in ["-journal", "-wal", "-shm"] {
                let p = root.join(format!("{DB}{suffix}"));
                match fs::symlink_metadata(&p) {
                    Ok(_) => {
                        fsx::plain(&p, true)?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        let lock = if create {
            File::create_new(root.join(LOCK))?
        } else {
            let lock = File::options()
                .read(true)
                .write(true)
                .open(root.join(LOCK))?;
            ensure!(
                fsx::file_id(&lock)?.links == 1,
                "LINK_REJECTED 资料库锁文件有额外链接"
            );
            lock
        };
        let lock = fsx::ExclusiveFileLock::try_acquire(lock)
            .context("WORKSPACE_BUSY 资料库正在使用，请先关闭另一个窗口")?;
        if create {
            fs::create_dir(root.join("objects"))?;
            fs::create_dir(root.join("staging"))?;
            File::create_new(&index)?;
        }
        let blob_id = fsx::directory_id(&fsx::directory(&root.join("objects"))?)?;
        let tmp_id = fsx::directory_id(&fsx::directory(&root.join("staging"))?)?;
        let mut conn = Connection::open_with_flags(
            &index,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA synchronous=FULL;")?;
        if create {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "INSERT INTO workspace VALUES (1,1,?1)",
                [serde_json::to_string(&State::default())?],
            )?;
            tx.commit()?;
        }
        let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            app == 1145262676 && version == 1,
            "VERSION_MISMATCH 资料库格式不兼容，请使用对应版本打开"
        );
        let (rev, body): (u64, String) = conn.query_row(
            "SELECT rev,body FROM workspace WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let state: State = serde_json::from_str(&body)?;
        ensure!(
            state.rev == rev && state.profile().is_ok(),
            "CORRUPT_WORKSPACE 资料库状态不完整"
        );
        for w in &state.works {
            ensure!(
                w.builds.contains(&w.selected.build_id),
                "CORRUPT_WORKSPACE 当前版本不存在"
            );
            for bid in &w.builds {
                ensure!(
                    conn.prepare_cached("SELECT 1 FROM builds WHERE id=?1 AND mod_id=?2")?
                        .exists(params![bid, w.id])?,
                    "CORRUPT_WORKSPACE 作品与版本不匹配"
                );
            }
        }
        Ok(Self {
            root,
            root_id,
            blob_id,
            tmp_id,
            conn,
            state,
            cache: HashMap::new(),
            _lock: lock,
        })
    }
    pub fn check(&self) -> Result<()> {
        fsx::is_dir_id(&self.root, self.root_id)?;
        fsx::is_dir_id(&self.root.join("objects"), self.blob_id)?;
        fsx::is_dir_id(&self.root.join("staging"), self.tmp_id)?;
        fsx::plain(&self.root.join(DB), true)?;
        Ok(())
    }
    pub fn scratch(&self) -> Result<TempDir> {
        self.check()?;
        Ok(tempfile::Builder::new()
            .prefix("scan-")
            .tempdir_in(self.root.join("staging"))?)
    }
    pub fn scan(&self, source: &Path) -> Result<Scan> {
        self.scan_with_game_check(source, fsx::game_like, None)
    }
    pub(crate) fn scan_with_game_check(
        &self,
        source: &Path,
        game_like: impl FnOnce(&Path) -> bool,
        arsenal_include: Option<&str>,
    ) -> Result<Scan> {
        let source = fsx::strict(source)?;
        ensure!(
            !fsx::overlap(&source, &self.root) && !game_like(&source),
            "BAD_PATH 来源不能与资料库或游戏目录重叠"
        );
        let scratch = self.scratch()?;
        let package = package::scan_with_bare_include(&source, scratch.path(), arsenal_include)?;
        let fingerprint = model::fingerprint(&package)?;
        Ok(Scan {
            package,
            fingerprint,
            source,
            _scratch: scratch,
        })
    }
    pub fn existing(&self, scan: &Scan) -> Result<Option<(String, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT mod_id,id FROM builds WHERE digest=?1 ORDER BY id LIMIT 1",
                [&scan.fingerprint],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    pub fn matched(&self, scan: &Scan) -> Result<Option<String>> {
        if let Some((mid, _)) = self.existing(scan)? {
            return Ok(Some(mid));
        }
        let p = &scan.package;
        Ok(p.guid
            .as_ref()
            .and_then(|g| {
                self.state
                    .works
                    .iter()
                    .find(|w| w.guid.as_ref() == Some(g) && w.loader == model::known_loader(p))
            })
            .map(|w| w.id.clone()))
    }
    pub fn catalog(&self, bid: &str) -> Result<(String, String)> {
        self.conn
            .query_row("SELECT name,digest FROM builds WHERE id=?1", [bid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .context("NOT_FOUND 找不到此版本")
    }
    pub fn get(&mut self, bid: &str) -> Result<Arc<Package>> {
        if let Some(p) = self.cache.get(bid) {
            return Ok(p.clone());
        }
        let (body, hash): (String, String) = self
            .conn
            .query_row("SELECT body,digest FROM builds WHERE id=?1", [bid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .context("NOT_FOUND 找不到此版本")?;
        let p: Package = serde_json::from_str(&body)?;
        ensure!(
            model::fingerprint(&p)? == hash,
            "CORRUPT_INDEX 版本记录已变化，请核对资料库"
        );
        let pkg = Arc::new(p);
        if self.cache.len() >= 32 {
            self.cache.clear();
        }
        self.cache.insert(bid.into(), pkg.clone());
        Ok(pkg)
    }
    pub fn object(&self, hash: &str) -> Result<PathBuf> {
        ensure!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "CORRUPT_INDEX 对象摘要无效"
        );
        Ok(self.root.join("objects").join(hash))
    }
    pub fn materialize(&self, scans: &[&Scan]) -> Result<()> {
        self.check()?;
        let mut seen = BTreeSet::new();
        for scan in scans {
            for f in scan.package.groups.iter().flat_map(|g| &g.files) {
                if !seen.insert(&f.sha256) {
                    continue;
                }
                let dst = self.object(&f.sha256)?;
                if dst.try_exists()? {
                    ensure!(
                        fsx::hash_file(&dst, f.size)? == f.sha256,
                        "CORRUPT_OBJECT 已有内容被改写，保留原件并停止导入"
                    );
                } else {
                    let tmp = scan
                        ._scratch
                        .path()
                        .join(format!("publish-{}", model::id()));
                    fsx::copy_verified(&f.source, &tmp, f.size, &f.sha256)?;
                    self.check()?;
                    fsx::publish_new(&tmp, &dst)?;
                }
            }
        }
        Ok(())
    }
    pub fn replay(&self, key: &str, intent: &str) -> Result<Option<Value>> {
        let entry: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT intent,result FROM requests WHERE key=?1",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((historical, result)) = entry {
            ensure!(
                historical == intent,
                "KEY_REUSED 同一请求编号不能用于不同操作"
            );
            let saved: Value = serde_json::from_str(&result)?;
            ensure!(
                saved["abandoned"] != true,
                "RESULT_UNKNOWN 此输出已停止核对，没有再次写入"
            );
            return Ok(Some(saved));
        }
        ensure!(
            !crate::publication::has_pending(self, key)?,
            "RESULT_UNKNOWN 上次输出尚未核对，请打开资料库查看，未重复写入"
        );
        ensure!(
            !crate::deploy::game::pending_request(self, key)?,
            "RESULT_UNKNOWN 上次部署尚未核对，请打开资料库查看"
        );
        #[cfg(windows)]
        ensure!(
            !crate::settings::live::pending_request(self, key)?,
            "RESULT_UNKNOWN 此请求关联尚未核对的 MOD 设置"
        );
        Ok(None)
    }
    pub fn save(&mut self, change: Save<'_>) -> Result<Value> {
        self.save_with_settings(change, None)
    }

    pub(crate) fn save_unchanged(&self, key: &str, intent: &str, result: Value) -> Result<Value> {
        self.check()?;
        let inserted = self.conn.execute(
            "INSERT INTO requests SELECT ?1,?2,rev,?3 FROM workspace WHERE singleton=1 AND rev=?4",
            params![key, intent, serde_json::to_string(&result)?, self.state.rev],
        )?;
        ensure!(inserted == 1, "STALE_REV 资料库已改变，请刷新");
        Ok(result)
    }

    pub(crate) fn save_with_settings(
        &mut self,
        mut change: Save<'_>,
        fill_settings: Option<(&str, &Package)>,
    ) -> Result<Value> {
        self.check()?;
        let prev = self.state.rev;
        ensure!(prev == change.state.rev, "STALE_REV 资料库已改变，请刷新");
        for bid in &change.remove_builds {
            crate::deploy::game::protect_build(self, bid)?;
        }
        change.state.rev += 1;
        let tx = self.conn.transaction()?;
        for b in &change.builds {
            Self::insert(&tx, b)?;
        }
        let mut settings_added = false;
        if let Some((bid, source)) = fill_settings
            && !source.settings_previews.is_empty()
        {
            let body: String =
                tx.query_row("SELECT body FROM builds WHERE id=?1", [bid], |row| {
                    row.get(0)
                })?;
            let mut indexed: Package = serde_json::from_str(&body)?;
            ensure!(
                model::fingerprint(&indexed)? == model::fingerprint(source)?,
                "CORRUPT_INDEX 无法核实相同包的设置说明"
            );
            if indexed.settings_previews.is_empty() {
                indexed
                    .settings_previews
                    .clone_from(&source.settings_previews);
                tx.execute(
                    "UPDATE builds SET body=?1 WHERE id=?2",
                    params![serde_json::to_string(&indexed)?, bid],
                )?;
                settings_added = true;
            }
        }
        if let Some((mid, hash, v)) = change.migration {
            tx.execute(
                "INSERT INTO migrations VALUES(?1,?2,?3)",
                params![mid, hash, serde_json::to_string(&v)?],
            )?;
        }
        for bid in &change.remove_builds {
            ensure!(
                !change.state.works.iter().any(|w| w.builds.contains(bid)),
                "IN_USE 此版本仍在使用"
            );
            tx.execute("DELETE FROM builds WHERE id=?1", [bid])?;
        }
        let n = tx.execute(
            "UPDATE workspace SET rev=?1,body=?2 WHERE singleton=1 AND rev=?3",
            params![
                change.state.rev,
                serde_json::to_string(&change.state)?,
                prev
            ],
        )?;
        ensure!(n == 1, "STALE_REV 资料库已改变，请刷新");
        tx.execute(
            "INSERT INTO requests VALUES(?1,?2,?3,?4)",
            params![
                change.key,
                change.intent,
                change.state.rev,
                serde_json::to_string(&change.result)?
            ],
        )?;
        tx.commit()?;
        if settings_added || !change.remove_builds.is_empty() {
            self.cache.clear()
        }
        self.state = change.state;
        Ok(change.result)
    }
    fn insert(tx: &Transaction<'_>, b: &NewBuild<'_>) -> Result<()> {
        let p = &b.scan.package;
        tx.execute(
            "INSERT INTO builds VALUES(?1,?2,?3,?4,?5)",
            params![
                b.id,
                b.mod_id,
                b.scan.fingerprint,
                p.name,
                serde_json::to_string(p)?
            ],
        )?;
        for f in p.groups.iter().flat_map(|g| &g.files) {
            tx.execute(
                "INSERT OR IGNORE INTO objects VALUES(?1,?2)",
                params![f.sha256, f.size],
            )?;
            tx.execute(
                "INSERT INTO assets VALUES(?1,?2,?3)",
                params![b.id, f.path, f.sha256],
            )?;
        }
        Ok(())
    }
    pub fn verify_all(&self) -> Result<Value> {
        self.check()?;
        let mut broken = vec![];
        let mut count = 0usize;
        let mut bytes = 0u64;
        let mut q=self.conn.prepare("SELECT DISTINCT objects.hash,objects.size FROM objects JOIN assets ON objects.hash=assets.hash ORDER BY objects.hash")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            let size: u64 = row.get(1)?;
            count += 1;
            bytes += size;
            if fsx::hash_file(&self.object(&hash)?, size).ok().as_ref() != Some(&hash) {
                broken.push(hash)
            }
        }
        Ok(json!({"objects":count,"bytes":bytes,"broken":broken}))
    }
    pub fn brief(&mut self) -> Result<Value> {
        let st = self.state.clone();
        let p = st.profile()?;
        let mut mods = vec![];
        for w in &st.works {
            let mut builds = vec![];
            for id in &w.builds {
                let (name, hash) = self.catalog(id)?;
                let records = w
                    .arsenal_sources
                    .iter()
                    .filter(|record| record.build_id == *id)
                    .collect::<Vec<_>>();
                builds.push(json!({"id":id,"name":name,"digest":hash,"arsenalSources":records}));
            }
            let pkg = self.get(&w.selected.build_id)?;
            let indices = w.selected.options.groups(&pkg)?;
            let number = p.members.iter().position(|m| m.mod_id == w.id);
            let enabled = if w.loader {
                st.loader.as_deref() == Some(&w.id)
            } else {
                p.enabled(&w.id)
            };
            let impacts = st
                .profiles
                .iter()
                .filter(|q| w.loader || q.members.iter().any(|m| m.mod_id == w.id))
                .map(
                    |q| json!({"name":q.name,"enabled":if w.loader{enabled}else{q.enabled(&w.id)}}),
                )
                .collect::<Vec<_>>();
            let mut entry = json!({"id":w.id,"name":w.name,"guid":w.guid,"loader":w.loader,"builds":builds,"selected":w.selected,
                "enabled":enabled,"rank":number,"description":pkg.description,"warnings":pkg.warnings,
                "options":pkg.options,"summary":model::stats(&pkg,&indices),"impacts":impacts});
            entry["update"] = json!(crate::updates::current(w, &pkg));
            if !pkg.settings_previews.is_empty() {
                entry["settingsPreviews"] = Value::Array(
                    pkg.settings_previews
                        .iter()
                        .map(|p| json!({"id":p.id,"name":p.name,"version":p.version,"searchText":p.search_text()}))
                        .collect(),
                );
            }
            mods.push(entry);
        }
        mods.sort_by_key(|v| v["rank"].as_u64().unwrap_or(u64::MAX));
        let profiles=st.profiles.iter().map(|p|json!({"id":p.id,"name":p.name,"revision":p.revision,"enabled":p.members.iter().filter(|m|m.enabled).count(),"members":p.members.len(),"migration":p.migration})).collect::<Vec<_>>();
        let bytes:u64=self.conn.query_row("SELECT COALESCE(SUM(size),0) FROM objects WHERE EXISTS(SELECT 1 FROM assets WHERE assets.hash=objects.hash)",[],|r|r.get(0))?;
        let pending = crate::publication::pending_list(self)?;
        let game_target = crate::deploy::game::status(self)?;
        Ok(
            json!({"id":st.id,"active":st.active,"loader":st.loader,"profiles":profiles,"mods":mods,
            "bytes":bytes,"location":fsx::display(&self.root),"pendingOutputs":pending,"gameTarget":game_target,
            "checkPrerelease":st.check_prerelease,"checkOnStartup":st.check_on_startup,
            "autoDownload":st.auto_download}),
        )
    }

    pub fn package_settings(&mut self, mod_id: &str, build_id: &str, id: &str) -> Result<Value> {
        ensure!(
            self.state.work(mod_id)?.selected.build_id == build_id,
            "PREVIEW_STALE MOD 版本已变化，请重新打开设置"
        );
        let pkg = self.get(build_id)?;
        let panel = pkg
            .settings_previews
            .iter()
            .find(|panel| panel.id == id)
            .context("NOT_FOUND 当前版本没有这份设置说明")?;
        Ok(serde_json::to_value(panel)?)
    }
}

pub fn insert_scan<'a>(
    state: &mut State,
    store: &Store,
    new: &mut Vec<NewBuild<'a>>,
    scan: &'a Scan,
    options: &Options,
    independent: bool,
) -> Result<(String, String, bool)> {
    options.groups(&scan.package)?;
    let pkg = &scan.package;
    let loader = model::known_loader(pkg);
    if let Some((m, b)) = store.existing(scan)? {
        return Ok((m, b, false));
    }
    if let Some(found) = new.iter().find(|n| n.scan.fingerprint == scan.fingerprint) {
        return Ok((found.mod_id.clone(), found.id.clone(), false));
    }
    let bid = model::id();
    let mid = if !independent
        && let Some(w) = state
            .works
            .iter_mut()
            .find(|w| pkg.guid.is_some() && w.guid == pkg.guid && w.loader == loader)
    {
        w.builds.push(bid.clone());
        w.id.clone()
    } else {
        let mid = model::id();
        state.works.push(Work {
            id: mid.clone(),
            name: pkg.name.clone(),
            guid: pkg.guid.clone(),
            loader,
            selected: Selection {
                build_id: bid.clone(),
                options: options.clone(),
            },
            builds: vec![bid.clone()],
            arsenal_sources: Vec::new(),
            update_settings: None,
        });
        mid
    };
    new.push(NewBuild {
        id: bid.clone(),
        mod_id: mid.clone(),
        scan,
    });
    Ok((mid, bid, true))
}

pub fn diff(a: &Package, b: &Package) -> Value {
    fn items(p: &Package) -> BTreeMap<&str, &str> {
        p.groups
            .iter()
            .flat_map(|g| &g.files)
            .map(|f| (f.path.as_str(), f.sha256.as_str()))
            .collect()
    }
    let old = items(a);
    let new = items(b);
    let mut hashes = BTreeMap::new();
    for h in old.values() {
        *hashes.entry(*h).or_insert(0usize) += 1;
    }
    let mut reused = 0;
    for h in new.values() {
        if let Some(n) = hashes.get_mut(h)
            && *n > 0
        {
            *n -= 1;
            reused += 1;
        }
    }
    let changed = new
        .iter()
        .filter(|(p, h)| old.get(**p).is_some_and(|o| o != *h))
        .map(|(p, _)| *p)
        .collect::<Vec<_>>();
    let added = new
        .keys()
        .filter(|p| !old.contains_key(**p))
        .copied()
        .collect::<Vec<_>>();
    let removed = old
        .keys()
        .filter(|p| !new.contains_key(**p))
        .copied()
        .collect::<Vec<_>>();
    json!({"changed":changed,"added":added,"removed":removed,"reused":reused,"oldFiles":old.len(),"newFiles":new.len()})
}

/// These matches are suggestions only. The user reviews a fresh selection for every version change.
pub fn recommendations(old: &Package, new: &Package, selected: &Options) -> Result<Vec<Value>> {
    let previous = selected.groups(old)?;
    let signatures = |g: &crate::package::Group| -> Vec<_> {
        let mut assets = g
            .files
            .iter()
            .map(|a| {
                (
                    a.path.rsplit('/').next().unwrap_or_default().to_owned(),
                    a.sha256.clone(),
                    a.size,
                )
            })
            .collect::<Vec<_>>();
        assets.sort();
        assets
    };
    let previous_files = previous
        .iter()
        .map(|i| signatures(&old.groups[*i]))
        .collect::<BTreeSet<_>>();
    let mut result = Vec::new();
    for (i, opt) in new.options.iter().enumerate() {
        if !opt.children.is_empty() || opt.include.is_empty() {
            continue;
        }
        let enabled = Options {
            enabled: BTreeSet::from([i]),
            ..Default::default()
        };
        let Ok(groups) = enabled.groups(new) else {
            continue;
        };
        if groups.is_empty() {
            continue;
        }
        let same_component = old
            .options
            .iter()
            .enumerate()
            .filter(|(_, o)| o.include == opt.include && o.children.is_empty())
            .map(|(k, _)| k)
            .collect::<Vec<_>>();
        let same_path = same_component.len() == 1
            && selected.enabled.contains(&same_component[0])
            && new
                .options
                .iter()
                .filter(|o| o.include == opt.include)
                .count()
                == 1;
        let same_files = groups
            .iter()
            .all(|gi| previous_files.contains(&signatures(&new.groups[*gi])));
        if same_files || same_path {
            result.push(json!({"index":i,"name":opt.name,"reason":if same_files{"之前已使用这些文件"}else{"与旧版启用的组件目录一致，内容可能有变化"}}));
        }
    }
    Ok(result)
}
