use super::{PairIdentity, WriteStep, current, platform, *};
use rusqlite::{OptionalExtension, params};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub(super) struct Evidence {
    length: usize,
    digest: String,
}

impl Evidence {
    pub(super) fn of(bytes: &[u8]) -> Self {
        Self {
            length: bytes.len(),
            digest: hex::encode(Sha256::digest(bytes)),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct CopyEvidence {
    identity: Option<Identity>,
    data: Evidence,
    complete: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    pub(super) operation: String,
    pub(super) setting: String,
    pub(super) pair: PairIdentity,
    pub(super) keys: Vec<String>,
    pub(super) descriptor: Evidence,
    original: CopyEvidence,
    expected: CopyEvidence,
}

pub(super) struct Pending {
    pub(super) key: String,
    pub(super) intent: String,
    pub(super) stage: String,
    pub(super) record: Record,
}

pub(super) fn present(store: &Store) -> Result<bool> {
    Ok(store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='mod_settings_writes')",
        [], |row| row.get(0),
    )?)
}

fn schema(store: &Store) -> Result<()> {
    store.conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS mod_settings_writes(
            request_key TEXT PRIMARY KEY, intent TEXT NOT NULL,
            root_identity TEXT NOT NULL, value_identity TEXT NOT NULL UNIQUE, setting_id TEXT NOT NULL,
            operation TEXT NOT NULL UNIQUE,
            stage TEXT NOT NULL CHECK(stage IN ('preparing','prepared','intent','resolved')),
            evidence TEXT NOT NULL,
            UNIQUE(root_identity, setting_id)
        )",
    )?;
    Ok(())
}

pub(super) fn begin(
    store: &Store,
    key: &str,
    intent: &str,
    id: &str,
    pair: PairIdentity,
    descriptor: &[u8],
    before: &[u8],
    after: &[u8],
    keys: Vec<String>,
) -> Result<Pending> {
    schema(store)?;
    let record = Record {
        operation: model::id(),
        setting: id.to_owned(),
        pair,
        keys,
        descriptor: Evidence::of(descriptor),
        original: CopyEvidence {
            identity: None,
            data: Evidence::of(before),
            complete: false,
        },
        expected: CopyEvidence {
            identity: None,
            data: Evidence::of(after),
            complete: false,
        },
    };
    store
        .conn
        .execute(
            "INSERT INTO mod_settings_writes VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'preparing', ?7)",
            params![
                key,
                intent,
                identity_key(pair.root),
                identity_key(pair.values),
                id,
                record.operation,
                serde_json::to_string(&record)?
            ],
        )
        .context("SETTINGS_BACKUP_UNSAFE 未能登记设置备份")?;
    Ok(Pending {
        key: key.to_owned(),
        intent: intent.to_owned(),
        stage: "preparing".into(),
        record,
    })
}

fn identity_key(id: Identity) -> String {
    format!("{:x}:{:x}", id.volume, id.index)
}

fn from_db(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, String, String)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn pending(raw: Option<(String, String, String, String)>) -> Result<Option<Pending>> {
    raw.map(|(key, intent, stage, body)| {
        let record: Record =
            serde_json::from_str(&body).context("SETTINGS_RECOVERY_REQUIRED 回执损坏")?;
        ensure!(
            uuid::Uuid::parse_str(&record.operation)
                .is_ok_and(|id| id.to_string() == record.operation),
            "{NEEDS_REVIEW}"
        );
        Ok(Pending {
            key,
            intent,
            stage,
            record,
        })
    })
    .transpose()
}

pub(super) fn by_key(store: &Store, key: &str) -> Result<Option<Pending>> {
    if !present(store)? {
        return Ok(None);
    }
    pending(store.conn.query_row(
        "SELECT request_key,intent,stage,evidence FROM mod_settings_writes WHERE request_key=?1",
        [key], from_db,
    ).optional()?)
}

pub(super) fn by_source(store: &Store, id: &str, pair: PairIdentity) -> Result<Option<Pending>> {
    if !present(store)? {
        return Ok(None);
    }
    let mut query = store.conn.prepare(
        "SELECT request_key,intent,stage,evidence FROM mod_settings_writes
         WHERE (root_identity=?1 AND setting_id=?2) OR value_identity=?3",
    )?;
    let mut rows = query.query_map(
        params![identity_key(pair.root), id, identity_key(pair.values)],
        from_db,
    )?;
    let found = rows.next().transpose()?;
    ensure!(
        rows.next().transpose()?.is_none(),
        "SETTINGS_SOURCE_CHANGED 现值文件关联到另一项未完成的设置操作，已保留原记录"
    );
    pending(found)
}

pub(super) fn pending_for_root(store: &Store, path: &Path) -> Result<Vec<String>> {
    if !present(store)? {
        return Ok(Vec::new());
    }
    let root = Source::open(path)?;
    let mut query = store.conn.prepare(
        "SELECT setting_id FROM mod_settings_writes WHERE root_identity=?1 ORDER BY setting_id",
    )?;
    let ids = query.query_map([identity_key(root.id)], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<Vec<String>>>()?)
}

pub(super) fn remember(
    conn: &rusqlite::Connection,
    rev: u64,
    key: &str,
    intent: &str,
    result: &Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO requests VALUES (?1,?2,?3,?4)",
        params![key, intent, rev, serde_json::to_string(result)?],
    )?;
    Ok(())
}

pub(super) fn finish(
    store: &Store,
    pending: &Pending,
    state: &str,
    recovery: Option<(&str, &str)>,
) -> Result<Value> {
    let result =
        json!({"state":state,"count":if state == "saved" { pending.record.keys.len() } else {0}});
    let tx = store.conn.unchecked_transaction()?;
    ensure!(
        tx.execute(
            "UPDATE mod_settings_writes SET stage='resolved'
        WHERE request_key=?1 AND operation=?2 AND stage=?3",
            params![pending.key, pending.record.operation, pending.stage]
        )? == 1,
        "{NEEDS_REVIEW}"
    );
    remember(&tx, store.state.rev, &pending.key, &pending.intent, &result)?;
    if let Some((key, intent)) = recovery {
        remember(&tx, store.state.rev, key, intent, &result)?;
    }
    tx.commit()?;
    Ok(result)
}

pub(super) fn retain_replaced(
    store: &Store,
    pending: &Pending,
    request: (&str, &str),
) -> Result<Value> {
    let tx = store.conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS mod_settings_retained (
            operation TEXT PRIMARY KEY, evidence TEXT NOT NULL
        );",
    )?;
    tx.execute(
        "INSERT INTO mod_settings_retained(operation,evidence) VALUES (?1,?2)",
        params![
            pending.record.operation,
            serde_json::to_string(&pending.record)?
        ],
    )?;
    ensure!(
        tx.execute(
            "DELETE FROM mod_settings_writes WHERE request_key=?1 AND operation=?2 AND stage='intent'",
            params![pending.key, pending.record.operation],
        )? == 1,
        "{NEEDS_REVIEW}"
    );
    let result = json!({"state":"retained","count":0,"backupRetained":true});
    remember(&tx, store.state.rev, &pending.key, &pending.intent, &result)?;
    remember(&tx, store.state.rev, request.0, request.1, &result)?;
    tx.commit()?;
    Ok(result)
}

fn backup_path(root: &Source, operation: &str, role: &str) -> PathBuf {
    root.anchor()
        .join(format!(".settings-recovery-{operation}.{role}"))
}

pub(super) fn protect_root(store: &Store) -> Result<(Source, platform::PrivateFiles)> {
    ensure!(
        fsx::local_existing(&store.root, true).as_ref() == Some(&store.root),
        "SETTINGS_BACKUP_UNSAFE 资料库不是可核实的本机位置"
    );
    let root = Source::open(&store.root)?;
    let files = platform::PrivateFiles::open(
        root._handles
            .last()
            .context("SETTINGS_BACKUP_UNSAFE 资料库不可访问")?,
    )?;
    Ok((root, files))
}

fn checkpoint(store: &Store, pending: &Pending) -> Result<()> {
    ensure!(store.conn.execute(
        "UPDATE mod_settings_writes SET evidence=?1 WHERE request_key=?2 AND operation=?3 AND stage='preparing'",
        params![serde_json::to_string(&pending.record)?, pending.key, pending.record.operation],
    )? == 1, "{NEEDS_REVIEW}");
    Ok(())
}

pub(super) fn transition(store: &Store, pending: &mut Pending, next: &str) -> Result<()> {
    ensure!(store.conn.execute(
        "UPDATE mod_settings_writes SET stage=?1 WHERE request_key=?2 AND operation=?3 AND stage=?4",
        params![next, pending.key, pending.record.operation, pending.stage],
    )? == 1, "{NEEDS_REVIEW}");
    pending.stage = next.into();
    Ok(())
}

pub(super) fn write_backups(
    store: &Store,
    pending: &mut Pending,
    protected: &(Source, platform::PrivateFiles),
    before: &[u8],
    after: &[u8],
    inject: &mut dyn FnMut(WriteStep) -> Result<()>,
) -> Result<()> {
    let (root, files) = protected;
    let mut first =
        files.create_empty(&backup_path(root, &pending.record.operation, "original"))?;
    pending.record.original.identity = Some(platform::identity(&first)?);
    checkpoint(store, pending)?;
    inject(WriteStep::OriginalReserved)?;
    write_checked(&mut first, before)?;
    pending.record.original.complete = true;
    checkpoint(store, pending)?;
    let mut second =
        files.create_empty(&backup_path(root, &pending.record.operation, "expected"))?;
    pending.record.expected.identity = Some(platform::identity(&second)?);
    checkpoint(store, pending)?;
    inject(WriteStep::ExpectedReserved)?;
    write_checked(&mut second, after)?;
    pending.record.expected.complete = true;
    checkpoint(store, pending)?;
    root.verify()?;
    transition(store, pending, "prepared")
}

fn write_checked(file: &mut File, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= MAX_BYTES,
        "SETTINGS_LIMIT 修改结果超过 1 MiB"
    );
    file.write_all(bytes)?;
    file.sync_all()?;
    ensure!(
        bytes == current(file)?,
        "SETTINGS_BACKUP_UNSAFE 写前备份未能回读"
    );
    Ok(())
}

pub(super) struct Backups {
    original: File,
    expected: File,
}

impl Backups {
    pub(super) fn read(&mut self) -> Result<(Vec<u8>, Vec<u8>)> {
        Ok((current(&mut self.original)?, current(&mut self.expected)?))
    }
}

pub(super) fn lock_backups(store: &Store, record: &Record) -> Result<Backups> {
    let (root, files) = protect_root(store)?;
    let read = |role, evidence: &CopyEvidence| {
        let mut file = files.open_existing(&backup_path(&root, &record.operation, role))?;
        let bytes = current(&mut file)?;
        ensure!(
            evidence.complete
                && Some(platform::identity(&file)?) == evidence.identity
                && Evidence::of(&bytes) == evidence.data,
            "{NEEDS_REVIEW}"
        );
        Ok(file)
    };
    Ok(Backups {
        original: read("original", &record.original)?,
        expected: read("expected", &record.expected)?,
    })
}

pub(super) fn clean(
    store: &Store,
    key: &str,
    inject: &mut dyn FnMut(WriteStep) -> Result<()>,
) -> Result<()> {
    let pending = by_key(store, key)?.context(NEEDS_REVIEW)?;
    ensure!(pending.stage == "resolved", "{NEEDS_REVIEW}");
    let root = Source::open(&store.root)?;
    let missing = |role| {
        fs::symlink_metadata(backup_path(&root, &pending.record.operation, role))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    if pending.record.original.identity.is_none()
        && pending.record.expected.identity.is_none()
        && missing("original")
        && missing("expected")
    {
        root.verify()?;
        return forget(store, &pending);
    }
    let (root, files) = protect_root(store)?;
    let clean_one = |role, evidence: &CopyEvidence| -> Result<()> {
        let path = backup_path(&root, &pending.record.operation, role);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        let expected_identity = evidence.identity.context(NEEDS_REVIEW)?;
        let mut file = files.open_existing(&path)?;
        ensure!(
            platform::identity(&file)? == expected_identity,
            "{NEEDS_REVIEW}"
        );
        let bytes = current(&mut file)?;
        // A registered, empty backup can be left behind before any backup data
        // was written. Unknown bytes or a substituted identity are kept.
        ensure!(
            (!evidence.complete && bytes.is_empty()) || Evidence::of(&bytes) == evidence.data,
            "{NEEDS_REVIEW}"
        );
        root.verify()?;
        platform::remove_on_close(&file)?;
        Ok(())
    };
    clean_one("original", &pending.record.original)?;
    inject(WriteStep::OriginalCleaned)?;
    clean_one("expected", &pending.record.expected)?;
    forget(store, &pending)
}

fn forget(store: &Store, pending: &Pending) -> Result<()> {
    ensure!(store.conn.execute("DELETE FROM mod_settings_writes WHERE request_key=?1 AND operation=?2 AND stage='resolved'",
        params![pending.key, pending.record.operation])? == 1, "{NEEDS_REVIEW}");
    Ok(())
}
