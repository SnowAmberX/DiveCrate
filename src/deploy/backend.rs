use super::*;
#[cfg(test)]
use rusqlite::{OptionalExtension, params};
use std::fs;
use std::io::Read;
#[cfg(test)]
use std::io::Write;
#[cfg(test)]
use tempfile::TempDir;

#[cfg(test)]
impl Trial {
    pub(super) fn create(store: &Store, fixture: &TempDir) -> Result<Self> {
        let fixture = checked_fixture(fixture)?;
        store.check()?;
        ensure!(
            !fsx::overlap(&store.root, &fixture.join("trial-roots")),
            "BAD_TARGET 库路径与目标路径重叠"
        );
        let id = model::id();
        let trial_roots = fixture.join("trial-roots");
        fs::create_dir(&trial_roots)?;
        let root = trial_roots.join(&id);
        fs::create_dir(&root)?;
        let trial = Self { id, fixture, root };
        for dir in [trial.data(), trial.stage(), trial.undo()] {
            fs::create_dir(dir)?;
        }
        let marker = trial.root.join("isolation");
        let marker_text = trial.marker_text(store);
        let mut marker_file = File::create_new(&marker)?;
        marker_file.write_all(marker_text.as_bytes())?;
        marker_file.sync_all()?;
        drop(marker_file);
        let lock = trial.root.join("target.lock");
        File::create_new(&lock)?.sync_all()?;
        sync_dir(&trial.root)?;
        sync_dir(&trial_roots)?;
        let record = Record {
            library_root: dir_key(&store.root)?,
            game_root: dir_key(&trial.root)?,
            data: dir_key(&trial.data())?,
            layout: Some(Layout {
                anchor: dir_key(&trial.fixture)?,
                marker: file_key(&marker)?,
                lock: file_key(&lock)?,
                stage: dir_key(&trial.stage())?,
                undo: dir_key(&trial.undo())?,
            }),
            active: None,
            pending: None,
            releasing: None,
            origin: None,
            handoff_pending: false,
            handoff_request: None,
        };
        store.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS isolated_deploy_trial(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                id TEXT UNIQUE NOT NULL, record TEXT NOT NULL
            )",
        )?;
        store.conn.execute(
            "INSERT INTO isolated_deploy_trial VALUES(1,?1,?2)",
            params![trial.id, serde_json::to_string(&record)?],
        )?;
        trial.verify(store, &record)?;
        Ok(trial)
    }

    pub(super) fn open(store: &Store, fixture: &TempDir, id: &str) -> Result<Self> {
        Self::open_child(store, fixture.path(), id)
    }

    pub(super) fn open_child(store: &Store, path: &Path, id: &str) -> Result<Self> {
        let fixture = checked_fixture_path(path)?;
        ensure!(
            uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id),
            "BAD_TARGET 隔离目标编号无效"
        );
        let root = fixture.join("trial-roots").join(id);
        let trial = Self {
            id: id.to_owned(),
            fixture,
            root,
        };
        trial.load(store)?;
        Ok(trial)
    }

    fn marker_text(&self, store: &Store) -> String {
        format!("{SCOPE}\n{}\n{}\n", store.state.id, self.id)
    }
}

#[cfg(test)]
impl Target for Trial {
    fn id(&self) -> &str {
        &self.id
    }

    fn scope(&self) -> &'static str {
        SCOPE
    }

    fn track_unrelated_entries(&self) -> bool {
        true
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    fn stage(&self) -> PathBuf {
        self.root.join("stage")
    }
    fn undo(&self) -> PathBuf {
        self.root.join("undo")
    }

    fn verify(&self, store: &Store, record: &Record) -> Result<()> {
        store.check()?;
        ensure!(
            !fsx::game_like(&self.root) && !fsx::overlap(&self.root, &store.root),
            "BAD_TARGET 隔离目标不能与游戏、资料库重叠"
        );
        let layout = record
            .layout
            .as_ref()
            .context("CORRUPT_RECEIPT 缺少隔离目录记录")?;
        ensure!(
            dir_key(&self.fixture)? == layout.anchor
                && dir_key(&store.root)? == record.library_root
                && dir_key(&self.root)? == record.game_root
                && dir_key(&self.data())? == record.data
                && dir_key(&self.stage())? == layout.stage
                && dir_key(&self.undo())? == layout.undo,
            "TARGET_CHANGED 资料库或隔离目录身份已变化"
        );
        let mut marker = fsx::plain(&self.root.join("isolation"), true)?;
        ensure!(
            Key::from(fsx::file_id(&marker)?) == layout.marker,
            "TARGET_CHANGED 隔离标记身份已变化"
        );
        let mut text = String::new();
        (&mut marker).take(1024).read_to_string(&mut text)?;
        ensure!(
            text == self.marker_text(store),
            "TARGET_CHANGED 隔离标记不属于此工作区"
        );
        Ok(())
    }

    fn lock(&self, record: &Record) -> Result<fsx::ExclusiveFileLock> {
        let layout = record
            .layout
            .as_ref()
            .context("CORRUPT_RECEIPT 缺少隔离目录记录")?;
        let lock = fsx::plain(&self.root.join("target.lock"), true)?;
        ensure!(
            Key::from(fsx::file_id(&lock)?) == layout.lock,
            "TARGET_CHANGED 隔离目标锁已变化"
        );
        fsx::ExclusiveFileLock::try_acquire(lock).context("TARGET_BUSY 隔离目标已有写者")
    }

    fn load(&self, store: &Store) -> Result<Record> {
        let body: Option<String> = store
            .conn
            .query_row(
                "SELECT record FROM isolated_deploy_trial WHERE singleton=1 AND id=?1",
                [&self.id],
                |row| row.get(0),
            )
            .optional()?;
        let record = serde_json::from_str(&body.context("BAD_TARGET 没有此隔离目标的库回执")?)?;
        self.verify(store, &record)?;
        Ok(record)
    }

    fn save(&self, store: &Store, record: &Record) -> Result<()> {
        self.verify(store, record)?;
        let changed = store.conn.execute(
            "UPDATE isolated_deploy_trial SET record=?1 WHERE singleton=1 AND id=?2",
            params![serde_json::to_string(record)?, self.id],
        )?;
        ensure!(changed == 1, "CORRUPT_RECEIPT 隔离回执已丢失");
        Ok(())
    }
}

#[cfg(test)]
fn checked_fixture(fixture: &TempDir) -> Result<PathBuf> {
    checked_fixture_path(fixture.path())
}

#[cfg(test)]
pub(super) fn checked_fixture_path(path: &Path) -> Result<PathBuf> {
    let path = fsx::directory(path)?;
    let expected = fixture_root()?;
    ensure!(
        !fsx::game_like(&path) && path.parent() == Some(&expected),
        "BAD_TARGET 只能使用测试程序创建的专用隔离目录"
    );
    Ok(path)
}

#[cfg(test)]
pub(super) fn fixture_root() -> Result<PathBuf> {
    #[cfg(windows)]
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("deploy-fixtures");
    fsx::directory(&root)
}

pub(super) fn dir_key(path: &Path) -> Result<Key> {
    fsx::directory_id(&fsx::directory(path)?).map(Key::from)
}

pub(super) fn file_key(path: &Path) -> Result<Key> {
    fsx::file_id(&fsx::plain(path, false)?).map(Key::from)
}

pub(super) fn is_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn require_empty(directory: &Path) -> Result<()> {
    ensure!(
        fs::read_dir(directory)?.next().is_none(),
        "NEEDS_ATTENTION 隔离目录包含未归属条目"
    );
    Ok(())
}

pub(super) fn foreigners(
    trial: &dyn Target,
    owned: &BTreeSet<&str>,
    requested: &BTreeSet<&str>,
) -> Result<BTreeMap<String, Foreign>> {
    let buckets = requested
        .iter()
        .chain(owned)
        .filter_map(|name| filename_parts(name).map(|parts| parts.0))
        .collect::<BTreeSet<_>>();
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(trial.data())? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .ok()
            .context("FOREIGN_TARGET 外部名称不能无损判定")?;
        if owned.contains(name.as_str()) {
            continue;
        }
        let folded = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
        ensure!(
            !requested.contains(folded.as_str())
                && !folded
                    .split_once(".patch_")
                    .is_some_and(|(archive, _)| buckets.contains(archive)),
            "FOREIGN_TARGET 外部文件 {name} 占用相关归档。请先用 Arsenal 等原管理器清除部署，资料库请保留。"
        );
        if !trial.track_unrelated_entries() {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        result.insert(
            name,
            Foreign {
                length: meta.len(),
                directory: meta.is_dir(),
                symlink: fsx::link(&meta),
            },
        );
    }
    Ok(result)
}

pub(super) fn inspect_steady(
    store: &Store,
    trial: &dyn Target,
    initialized: bool,
    owned: Option<&BTreeMap<String, Owned>>,
    desired: &BTreeMap<String, Desired>,
) -> Result<(BTreeMap<String, Foreign>, BTreeMap<String, Owned>)> {
    if initialized {
        require_empty(&trial.stage())?;
        require_empty(&trial.undo())?;
    } else {
        ensure!(owned.is_none(), "CORRUPT_RECEIPT 已部署的目标缺少工作目录");
    }
    let mut inspector = Inspector::default();
    let active = owned.cloned().unwrap_or_default();
    let names = active.keys().map(String::as_str).collect();
    let requested = desired.keys().map(String::as_str).collect();
    let foreign = foreigners(trial, &names, &requested)?;
    for (name, item) in &active {
        inspector.object(store, &item.wanted)?;
        let at = owned_path(&trial.data(), name)?;
        ensure!(is_present(&at)?, "MISSING_OWNED 已管理文件缺失，暂停操作");
        inspector
            .owned(&at, item)
            .context("DRIFT_CHANGED 已管理文件身份或内容发生变化")?;
    }
    for item in desired.values() {
        inspector.object(store, item)?;
    }
    inspector.finish()?;
    Ok((foreign, active))
}

#[derive(Default)]
pub(super) struct Inspector {
    paths: BTreeMap<PathBuf, Key>,
    seen: BTreeMap<Key, Physical>,
}

struct Physical {
    data: Data,
    aliases: usize,
    links: u64,
}

impl Inspector {
    pub(super) fn object(&mut self, store: &Store, item: &Desired) -> Result<()> {
        self.check(&store.object(&item.data.hash)?, item.source, &item.data)
            .context("CORRUPT_OBJECT 库内容、链接或身份发生变化")
    }

    pub(super) fn owned(&mut self, path: &Path, item: &Owned) -> Result<()> {
        ensure!(
            (item.identity == item.wanted.source) == (item.wanted.mode == Mode::Link),
            "DRIFT_CHANGED 回执记录的建链方式与身份不一致"
        );
        self.check(path, item.identity, &item.wanted.data)
    }

    fn check(&mut self, path: &Path, key: Key, data: &Data) -> Result<()> {
        if let Some(known_key) = self.paths.insert(path.to_path_buf(), key) {
            ensure!(
                known_key == key && self.seen.get(&key).is_some_and(|known| &known.data == data),
                "DRIFT_CHANGED 同一路径出现不同所有权证据"
            );
            return Ok(());
        }
        let file = fsx::plain(path, false)?;
        let identity = fsx::file_id(&file)?;
        ensure!(
            Key::from(identity) == key && identity.links != 0,
            "DRIFT_CHANGED 文件身份不匹配"
        );
        if let Some(previous) = self.seen.get_mut(&key) {
            ensure!(
                previous.data == *data && previous.links == identity.links,
                "DRIFT_CHANGED 同一对象的观测证据不一致"
            );
            previous.aliases += 1;
        } else {
            ensure!(
                fsx::hash_to(file, std::io::sink(), data.size)? == data.hash,
                "DRIFT_CHANGED 内容摘要不匹配"
            );
            let after = fsx::file_id(&fsx::plain(path, false)?)?;
            ensure!(after == identity, "DRIFT_CHANGED 摘要核对期间文件身份变化");
            self.seen.insert(
                key,
                Physical {
                    data: data.clone(),
                    aliases: 1,
                    links: identity.links,
                },
            );
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<()> {
        ensure!(
            self.seen
                .into_values()
                .all(|known| known.aliases as u64 == known.links),
            "UNKNOWN_LINK 文件链接数与库及回执所证明的名字不一致"
        );
        Ok(())
    }
}

/// Recheck one concrete name immediately before a conditional rename or removal.
pub(super) fn verify_one(path: &Path, item: &Owned) -> Result<()> {
    Inspector::default()
        .owned(path, item)
        .context("DRIFT_CHANGED 拒绝移动已更换或改写的文件")
}

/// Discard a partial copy only after matching its recorded identity and bytes.
pub(super) fn verified_copy_prefix(
    store: &Store,
    stage_path: &Path,
    wanted: &Desired,
    identity: Key,
) -> Result<Owned> {
    use sha2::{Digest, Sha256};

    let mut stage = fsx::plain(stage_path, true)?;
    let before = fsx::file_id(&stage)?;
    let len = stage.metadata()?.len();
    ensure!(
        Key::from(before) == identity && len <= wanted.data.size,
        "NEEDS_ATTENTION 暂存副本身份或长度不符合记录"
    );
    let mut original = fsx::plain(&store.object(&wanted.data.hash)?, false)?;
    ensure!(
        Key::from(fsx::file_id(&original)?) == wanted.source,
        "CORRUPT_OBJECT 对照源已被替换"
    );
    let mut offset = 0;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut compare = [0u8; 64 * 1024];
    while offset < len {
        let take = (len - offset).min(buf.len() as u64) as usize;
        stage.read_exact(&mut buf[..take])?;
        original.read_exact(&mut compare[..take])?;
        ensure!(
            buf[..take] == compare[..take],
            "NEEDS_ATTENTION 未完成的暂存副本曾被改动，已保留"
        );
        digest.update(&buf[..take]);
        offset += take as u64;
    }
    ensure!(
        fsx::file_id(&fsx::plain(stage_path, true)?)? == before,
        "NEEDS_ATTENTION 暂存副本在核对期间被替换"
    );
    let mut wanted = wanted.clone();
    wanted.data = Data {
        hash: hex::encode(digest.finalize()),
        size: len,
    };
    Ok(Owned { wanted, identity })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RenamePoint {
    BeforeRename,
    AfterRename,
}

pub(super) fn move_owned(from: &Path, to: &Path, item: &Owned, inward: bool) -> Result<()> {
    move_with_hook(from, to, item, inward, &mut |_| Ok(()))
}

pub(super) fn move_with_hook(
    from: &Path,
    to: &Path,
    item: &Owned,
    inward: bool,
    hook: &mut dyn FnMut(RenamePoint) -> Result<()>,
) -> Result<()> {
    let from_dir = from.parent().context("BAD_TARGET 路径缺少父目录")?;
    let to_dir = to.parent().context("BAD_TARGET 路径缺少父目录")?;
    let sides = (dir_key(from_dir)?, dir_key(to_dir)?);
    verify_one(from, item)?;
    ensure!(
        (dir_key(from_dir)?, dir_key(to_dir)?) == sides && file_key(from)? == item.identity,
        "DRIFT_CHANGED 改名前文件名或目录已变更"
    );
    hook(RenamePoint::BeforeRename)?;
    fsx::publish_new(from, to)?;
    let moved = fsx::plain(to, false)?;
    let identity = Key::from(fsx::file_id(&moved)?);
    hook(RenamePoint::AfterRename)?;
    if let Err(error) = verify_one(to, item) {
        // A successful no-replace move into a private directory proves which
        // name we populated. Put that same file back only into a vacant origin.
        if inward
            && (dir_key(from_dir)?, dir_key(to_dir)?) == sides
            && !is_present(from)?
            && file_key(to)? == identity
        {
            fsx::publish_new(to, from)
                .context("NEEDS_ATTENTION 原位置发生变化，已保留移出的文件")?;
            ensure!(
                file_key(from)? == identity,
                "NEEDS_ATTENTION 退回时原位置又发生变化"
            );
            sync_dir(from_dir)?;
            sync_dir(to_dir)?;
            return Err(error.context("DRIFT_CHANGED 移动时检测到变化，文件已无覆盖退回原位"));
        }
        return Err(error.context("NEEDS_ATTENTION 无法安全退回，未覆盖；已保留文件供核对"));
    }
    ensure!(
        (dir_key(from_dir)?, dir_key(to_dir)?) == sides,
        "TARGET_CHANGED 改名期间目录身份变化"
    );
    sync_dir(from_dir)?;
    sync_dir(to_dir)?;
    Ok(())
}

pub(super) fn remove_owned(path: &Path, item: &Owned) -> Result<()> {
    ensure!(
        (item.identity == item.wanted.source) == (item.wanted.mode == Mode::Link),
        "DRIFT_CHANGED 回执记录的建链方式与身份不一致"
    );
    remove_verified_file(path, item.identity, &item.wanted.data, false)
}

pub(super) fn remove_control_file(path: &Path, identity: Key, contents: &[u8]) -> Result<()> {
    use sha2::{Digest, Sha256};
    let data = Data {
        hash: hex::encode(Sha256::digest(contents)),
        size: contents.len() as u64,
    };
    remove_verified_file(path, identity, &data, true)
}

#[cfg(windows)]
fn remove_verified_file(path: &Path, identity: Key, data: &Data, unique: bool) -> Result<()> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::GENERIC_READ;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, SetFileInformationByHandle,
    };
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && !fsx::link(&meta),
        "DRIFT_CHANGED 待清理名称已变更"
    );
    let before = fsx::file_id(&file)?;
    ensure!(
        Key::from(before) == identity
            && (!unique || before.links == 1)
            && fsx::hash_to(file.try_clone()?, std::io::sink(), data.size)? == data.hash
            && fsx::file_id(&fsx::plain(path, unique)?)? == before,
        "DRIFT_CHANGED 待清理文件身份或摘要不匹配"
    );
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // Delete only the specific name bound to this verified handle.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    drop(file);
    ensure!(
        !is_present(path)?,
        "NEEDS_ATTENTION 待清理名称仍被其他读者占用"
    );
    Ok(())
}

#[cfg(windows)]
pub(super) fn sync_dir(_: &Path) -> Result<()> {
    // File writes flush their handles and the no-replace rename uses WRITE_THROUGH.
    // Directory flush behavior is not established for a production Windows game target.
    Ok(())
}

#[cfg(windows)]
pub(super) fn available(path: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut bytes = 0_u64;
    // The path remains alive and terminated, and bytes points to initialized writable storage.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .context("SPACE_UNKNOWN 无法核对隔离卷可用空间");
    }
    Ok(bytes)
}

#[cfg(windows)]
pub(super) fn same_mount(_: &Path, _: &Path) -> Result<bool> {
    Ok(true)
}
