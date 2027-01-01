mod journal;

use super::{live_windows as platform, *};
use crate::{model, store::Store};
use journal::{Evidence, by_key, by_source, remember};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    io::Write,
    time::{Duration, Instant, SystemTime},
};

const NEEDS_REVIEW: &str = "SETTINGS_RECOVERY_REQUIRED 这份设置有未核对的编辑，请先查看恢复状态";
const NEEDS_ORIGINAL: &str =
    "SETTINGS_SOURCE_CHANGED 无法核对替换后的设置。请核对原文件和配对描述，原备份会保留。";
const TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    key: String,
    value: String,
}

pub(crate) struct Grant {
    root: PathBuf,
    id: String,
    pair: PairIdentity,
    revision: String,
    until: Instant,
    recovery_only: bool,
    replacement_review: RefCell<Option<(String, SystemTime)>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PairIdentity {
    root: Identity,
    descriptor: Identity,
    values: Identity,
}

struct LockedPair {
    source: Source,
    id: String,
    descriptor: File,
    values: File,
    identity: PairIdentity,
}

impl LockedPair {
    fn open(root: &Path, id: &str, write: bool) -> Result<Self> {
        ensure!(valid_stem(id), "BAD_SETTINGS_ID 设置名称无效");
        let source = Source::open(root)?;
        let desc = format!("{id}{DESCRIPTOR}");
        let val = format!("{id}{SETTINGS}");
        let entries = Entries::list(&source)?;
        entries.verify_name(&desc)?;
        entries.verify_name(&val)?;
        let descriptor = platform::open_pair_member(&source.anchor().join(&desc), false)?;
        let values = platform::open_pair_member(&source.anchor().join(&val), write)?;
        let identity = PairIdentity {
            root: source.id,
            descriptor: platform::identity(&descriptor)?,
            values: platform::identity(&values)?,
        };
        let pair = Self {
            source,
            id: id.into(),
            descriptor,
            values,
            identity,
        };
        pair.verify_paths()?;
        Ok(pair)
    }

    fn verify_paths(&self) -> Result<Entries> {
        self.source.verify()?;
        let entries = Entries::list(&self.source)?;
        let descriptor = format!("{}{DESCRIPTOR}", self.id);
        let values = format!("{}{SETTINGS}", self.id);
        entries.verify_name(&descriptor)?;
        entries.verify_name(&values)?;
        let known = |file| {
            platform::open_pair_member(&self.source.anchor().join(file), false)
                .and_then(|handle| platform::identity(&handle))
        };
        // Reopening the values path must share the existing writer's access.
        let value_at = fsx::plain(&self.source.anchor().join(&values), true)?;
        ensure!(
            platform::identity(&self.descriptor)? == self.identity.descriptor
                && known(&descriptor)? == self.identity.descriptor
                && platform::identity(&self.values)? == self.identity.values
                && platform::identity(&value_at)? == self.identity.values,
            "SETTINGS_SOURCE_CHANGED 已核对的文件身份发生变化"
        );
        check_unique_claim(&self.source, &entries, &self.id)?;
        Ok(entries)
    }

    fn current(&mut self) -> Result<Pair> {
        let descriptor = Snapshot {
            identity: self.identity.descriptor,
            bytes: current(&mut self.descriptor)?,
        };
        let values = Snapshot {
            identity: self.identity.values,
            bytes: current(&mut self.values)?,
        };
        Ok(Pair { descriptor, values })
    }
}

fn check_unique_claim(source: &Source, entries: &Entries, id: &str) -> Result<()> {
    let chosen = format!("{id}{DESCRIPTOR}");
    let target = equivalent_name(&format!("{id}{SETTINGS}"));
    ensure!(
        entries.names.len() <= 1024,
        "SETTINGS_LIMIT 设置目录条目超过核对上限"
    );
    for path in entries
        .names
        .iter()
        .filter(|path| *path != &chosen && path.to_ascii_lowercase().ends_with(DESCRIPTOR))
    {
        let raw = source
            .read(path)
            .context("SETTINGS_DESCRIPTION_UNSAFE 无法核对其他设置描述的归属")?;
        let duplicate = Definition::parse(&raw.bytes)
            .ok()
            .and_then(|desc| desc.settings)
            .is_some_and(|name| equivalent_name(&name) == target);
        ensure!(
            !duplicate,
            "SETTINGS_TARGET_MISMATCH 多个描述指向同一份设置，不能直接编辑"
        );
    }
    Ok(())
}

fn current(file: &mut File) -> Result<Vec<u8>> {
    file.rewind()?;
    read_limited(file)
}

fn is_replacement(pending: &journal::Pending, id: &str, pair: PairIdentity) -> Result<bool> {
    let original = pending.record.pair;
    let replaced = original.values != pair.values;
    ensure!(
        pending.record.setting == id
            && original.root == pair.root
            && original.descriptor == pair.descriptor
            && (!replaced || pending.stage == "intent"),
        "{NEEDS_ORIGINAL}"
    );
    Ok(replaced)
}

impl Grant {
    pub(crate) fn authorize(store: &Store, root: &Path, id: &str, digest: &str) -> Result<Self> {
        let known = platform::current_root()
            .context("SETTINGS_READ_ONLY 无法核实 Windows 当前用户的设置位置")?;
        ensure!(
            known == root && !fsx::overlap(&known, &store.root),
            "SETTINGS_READ_ONLY 只能直接编辑当前用户的游戏设置目录"
        );
        Self::for_root(store, known, id, digest)
    }

    fn for_root(store: &Store, root: PathBuf, id: &str, digest: &str) -> Result<Self> {
        ensure!(valid_stem(id), "BAD_SETTINGS_ID 设置名称无效");
        let source = Source::open(&root)?;
        let entries = Entries::list(&source)?;
        let desc = format!("{id}{DESCRIPTOR}");
        let val = format!("{id}{SETTINGS}");
        entries.verify_name(&desc)?;
        entries.verify_name(&val)?;
        check_unique_claim(&source, &entries, id)?;
        let descriptor = source.read(&desc)?;
        let values = source.read(&val)?;
        let pair = PairIdentity {
            root: source.id,
            descriptor: descriptor.identity,
            values: values.identity,
        };
        let revision = pair_digest(source.id, &descriptor, &values);
        let pending = by_source(store, id, pair)?;
        ensure!(
            revision == digest || pending.is_some() && digest.is_empty(),
            "SETTINGS_SOURCE_CHANGED 设置已在外部变化，请重新查看"
        );
        if let Some(pending) = &pending {
            ensure!(
                !is_replacement(pending, id, pair)?
                    || pending.record.descriptor == Evidence::of(&descriptor.bytes),
                "{NEEDS_ORIGINAL}"
            );
        } else {
            ensure!(
                !load(&source, &entries, id).panel.digest.is_empty(),
                "SETTINGS_READ_ONLY 未找到可编辑的设置配对"
            );
        }
        Ok(Self {
            root,
            id: id.into(),
            pair,
            revision,
            until: Instant::now() + TTL,
            recovery_only: pending.is_some(),
            replacement_review: RefCell::new(None),
        })
    }

    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    pub(crate) fn inspect_system(&self, store: &Store) -> Result<Value> {
        self.ensure_system_root()?;
        self.inspect(store)
    }

    fn inspect(&self, store: &Store) -> Result<Value> {
        self.require_fresh(&self.revision)?;
        let source = Source::open(&self.root)?;
        let entries = Entries::list(&source)?;
        let descriptor_name = format!("{}{DESCRIPTOR}", self.id);
        let values_name = format!("{}{SETTINGS}", self.id);
        entries.verify_name(&descriptor_name)?;
        entries.verify_name(&values_name)?;
        check_unique_claim(&source, &entries, &self.id)?;
        let descriptor = source.read(&descriptor_name)?;
        let values = source.read(&values_name)?;
        ensure!(
            source.id == self.pair.root
                && descriptor.identity == self.pair.descriptor
                && values.identity == self.pair.values
                && pair_digest(source.id, &descriptor, &values) == self.revision,
            "SETTINGS_SOURCE_CHANGED 设置已在外部变化，请重新查看"
        );
        let loaded = load(&source, &entries, &self.id);
        ensure!(
            (loaded.panel.digest.is_empty() || loaded.panel.digest == self.revision)
                && descriptor.same(&source.read(&descriptor_name)?)
                && values.same(&source.read(&values_name)?),
            "SETTINGS_SOURCE_CHANGED 设置已在外部变化，请重新查看"
        );
        let mut panel = serde_json::to_value(loaded.panel)?;
        panel["settingsRevision"] = json!(self.revision);
        if let Some(pending) = by_source(store, &self.id, self.pair)? {
            panel["pendingWrite"] = json!({
                "operationId": pending.record.operation,
                "cleanupOnly": pending.stage == "resolved"
            });
        }
        Ok(panel)
    }

    fn require_fresh(&self, digest: &str) -> Result<()> {
        ensure!(
            self.until > Instant::now() && self.revision == digest,
            "SETTINGS_SOURCE_CHANGED 设置授权或版本已过期，请重新打开"
        );
        Ok(())
    }

    pub(crate) fn save(
        &self,
        store: &Store,
        digest: &str,
        changes: Vec<Edit>,
        key: &str,
        expected_rev: Option<u64>,
    ) -> Result<Value> {
        self.ensure_system_root()?;
        self.save_with(
            store,
            digest,
            changes,
            key,
            expected_rev,
            &mut crate::deploy::game::require_game_closed,
            &mut |_| Ok(()),
        )
    }

    fn ensure_system_root(&self) -> Result<()> {
        ensure!(
            self.until > Instant::now() && platform::current_root().as_ref() == Some(&self.root),
            "SETTINGS_READ_ONLY 系统设置位置或授权已改变"
        );
        Ok(())
    }

    fn save_with(
        &self,
        store: &Store,
        digest: &str,
        changes: Vec<Edit>,
        key: &str,
        expected_rev: Option<u64>,
        guard: &mut dyn FnMut() -> Result<()>,
        inject: &mut dyn FnMut(WriteStep) -> Result<()>,
    ) -> Result<Value> {
        validate_key(key)?;
        ensure!(
            !changes.is_empty() && changes.len() <= 512,
            "BAD_INPUT 设置改动数量无效"
        );
        let mut edits = BTreeMap::new();
        for change in changes {
            ensure!(
                edits.insert(change.key, change.value).is_none(),
                "BAD_INPUT 设置项重复"
            );
        }
        let intent = model::digest(&("saveModSettings", &self.id, self.pair, digest, &edits))?;
        if let Some(result) = store.replay(key, &intent)? {
            return Ok(result);
        }
        ensure!(
            !self.recovery_only,
            "SETTINGS_READ_ONLY 请重新确认保存，新文件不能沿用恢复时的授权"
        );
        ensure!(
            expected_rev == Some(store.state.rev),
            "STALE_REV 资料库已经变化，请先刷新再操作"
        );
        self.require_fresh(digest)?;
        store.check()?;
        ensure!(
            by_key(store, key)?.is_none() && by_source(store, &self.id, self.pair)?.is_none(),
            "{NEEDS_REVIEW}"
        );
        guard()?;
        let mut pair = LockedPair::open(&self.root, &self.id, true)?;
        ensure!(
            pair.identity == self.pair,
            "SETTINGS_SOURCE_CHANGED 描述或原值已被替换"
        );
        let entries = pair.verify_paths()?;
        let loaded = load(&pair.source, &entries, &self.id);
        let rendered = render_loaded(&loaded, digest, &edits)?;
        let snapshot = loaded.snapshot.context("SETTINGS_READ_ONLY 原值不可用")?;
        let before = snapshot.values.bytes;
        if rendered == before {
            let result = json!({"state":"unchanged","count":0});
            remember(&store.conn, store.state.rev, key, &intent, &result)?;
            return Ok(result);
        }

        let protected = journal::protect_root(store)?;
        let mut pending = journal::begin(
            store,
            key,
            &intent,
            &self.id,
            pair.identity,
            &snapshot.descriptor.bytes,
            &before,
            &rendered,
            edits.into_keys().collect(),
        )?;
        inject(WriteStep::Registered)?;
        journal::write_backups(store, &mut pending, &protected, &before, &rendered, inject)?;
        let backups = journal::lock_backups(store, &pending.record)?;

        inject(WriteStep::Prepared)?;
        pair.verify_paths()?;
        let check = pair.current()?;
        ensure!(
            pair_digest(pair.identity.root, &check.descriptor, &check.values) == digest,
            "SETTINGS_SOURCE_CHANGED 确认后设置发生变化"
        );
        guard()?;
        store.check()?;
        journal::transition(store, &mut pending, "intent")?;
        inject(WriteStep::Intent)?;
        guard()?;
        pair.values.rewind()?;
        pair.values.set_len(0)?;
        inject(WriteStep::Truncated)?;
        pair.values.write_all(&rendered)?;
        pair.values.sync_all()?;
        let persisted = current(&mut pair.values)?;
        ensure!(persisted == rendered, "{NEEDS_REVIEW}");
        SettingsText::parse(&persisted)?;
        ensure!(
            platform::identity(&pair.values)? == pending.record.pair.values,
            "{NEEDS_REVIEW}"
        );
        inject(WriteStep::Verified)?;
        let result = journal::finish(store, &pending, "saved", None)?;
        drop(backups);
        Ok(cleanup_result(store, key, result, inject))
    }

    pub(crate) fn recover(
        &self,
        store: &Store,
        digest: &str,
        operation: &str,
        keep_current: bool,
        key: &str,
    ) -> Result<Value> {
        self.ensure_system_root()?;
        validate_key(key)?;
        let intent = model::digest(&(
            "recoverModSettings",
            &self.id,
            self.pair,
            operation,
            digest,
            keep_current,
        ))?;
        self.recover_with(
            store,
            digest,
            operation,
            keep_current,
            Some((key, &intent)),
            &mut crate::deploy::game::require_game_closed,
        )
    }

    fn recover_with(
        &self,
        store: &Store,
        digest: &str,
        operation: &str,
        keep_current: bool,
        request: Option<(&str, &str)>,
        guard: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        self.require_fresh(digest)?;
        let previously_shown = self.replacement_review.borrow_mut().take();
        store.check()?;
        let replay = request
            .map(|(key, intent)| store.replay(key, intent))
            .transpose()?
            .flatten();
        let pending = by_source(store, &self.id, self.pair)?;
        if pending.is_none() && replay.is_none() {
            return Ok(json!({"state":"absent"}));
        }
        if let Some(pending) = &pending {
            ensure!(pending.record.operation == operation, "{NEEDS_REVIEW}");
            is_replacement(pending, &self.id, self.pair)?;
            if pending.stage == "resolved" {
                return Ok(cleanup_result(
                    store,
                    &pending.key,
                    replay.unwrap_or_else(|| json!({"state":"cleaned"})),
                    &mut |_| Ok(()),
                ));
            }
        }
        guard()?;
        let mut pair = LockedPair::open(&self.root, &self.id, false)?;
        ensure!(pair.identity == self.pair, "{NEEDS_REVIEW}");
        let actual = pair.current()?;
        ensure!(
            pair_digest(pair.identity.root, &actual.descriptor, &actual.values) == digest,
            "{NEEDS_REVIEW}"
        );
        if let Some(replay) = replay {
            return Ok(replay);
        }
        let pending = pending.context(NEEDS_REVIEW)?;
        ensure!(
            Evidence::of(&actual.descriptor.bytes) == pending.record.descriptor,
            "{NEEDS_REVIEW}"
        );
        if pending.stage != "intent" {
            let result = journal::finish(store, &pending, "notCommitted", request)?;
            return Ok(cleanup_result(store, &pending.key, result, &mut |_| Ok(())));
        }
        let mut backups = journal::lock_backups(store, &pending.record)?;
        let (original, expected) = backups.read()?;
        guard()?;
        if is_replacement(&pending, &self.id, pair.identity)? {
            let stamp = pair.values.metadata()?.modified()?;
            let entries = pair.verify_paths()?;
            let complete = load(&pair.source, &entries, &self.id).panel.digest == digest;
            let checked = pair.current()?;
            ensure!(
                actual.descriptor.same(&checked.descriptor)
                    && actual.values.same(&checked.values)
                    && pair.values.metadata()?.modified()? == stamp,
                "{NEEDS_ORIGINAL}"
            );
            if !keep_current {
                if complete {
                    self.replacement_review
                        .replace(Some((operation.to_owned(), stamp)));
                }
                return Ok(json!({
                    "state":"needsReview", "complete":complete, "replacement":true,
                    "differences":differences(&pending.record.keys, &actual, &original, &expected)?
                }));
            }
            ensure!(complete, "{NEEDS_ORIGINAL}");
            ensure!(
                previously_shown
                    .as_ref()
                    .is_some_and(|(key, time)| key == operation && *time == stamp),
                "SETTINGS_SOURCE_CHANGED 请先重新核对当前的完整新文件"
            );
            let request = request.context("KEY_REQUIRED 操作缺少请求编号")?;
            guard()?;
            pair.verify_paths()?;
            let checked = pair.current()?;
            ensure!(
                actual.descriptor.same(&checked.descriptor)
                    && actual.values.same(&checked.values)
                    && pair.values.metadata()?.modified()? == stamp,
                "{NEEDS_ORIGINAL}"
            );
            return journal::retain_replaced(store, &pending, request);
        }
        let state = if actual.values.bytes == original {
            "notCommitted"
        } else if actual.values.bytes == expected {
            "saved"
        } else {
            let entries = pair.verify_paths()?;
            let complete = !load(&pair.source, &entries, &self.id)
                .panel
                .digest
                .is_empty();
            if keep_current {
                ensure!(
                    complete,
                    "SETTINGS_RECOVERY_REQUIRED 现值不完整。请核对原文件，程序会保留备份。"
                );
                "retained"
            } else {
                return Ok(json!({
                    "state":"needsReview",
                    "complete":complete,
                    "partial":expected.starts_with(&actual.values.bytes) && actual.values.bytes.len() < expected.len(),
                    "differences": differences(&pending.record.keys, &actual, &original, &expected)?,
                }));
            }
        };
        let result = journal::finish(store, &pending, state, request)?;
        drop(backups);
        Ok(cleanup_result(store, &pending.key, result, &mut |_| Ok(())))
    }
}

fn differences(keys: &[String], pair: &Pair, original: &[u8], expected: &[u8]) -> Result<Value> {
    let fields = Definition::parse(&pair.descriptor.bytes)?.fields()?;
    let before = SettingsText::parse(original)?;
    let after = SettingsText::parse(expected)?;
    let now = SettingsText::parse(&pair.values.bytes).ok();
    let differences = fields
        .iter()
        .filter(|field| !field.read_only && keys.contains(&field.key))
        .map(|field| {
            let show = |text: &SettingsText<'_>| {
                text.value(&field.key).map(|value| {
                    settings_schema::normalize(field, value).unwrap_or_else(|_| "格式未核实".into())
                })
            };
            json!({"label":field.label,"original":show(&before),"expected":show(&after),
                "current":now.as_ref().and_then(show),"currentReadable":now.is_some()})
        })
        .collect::<Vec<_>>();
    Ok(json!(differences))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteStep {
    Registered,
    OriginalReserved,
    ExpectedReserved,
    Prepared,
    Intent,
    Truncated,
    Verified,
    OriginalCleaned,
}

fn validate_key(key: &str) -> Result<()> {
    ensure!((1..=128).contains(&key.len()), "KEY_REQUIRED 操作编号无效");
    Ok(())
}

fn cleanup_result(
    store: &Store,
    key: &str,
    mut result: Value,
    inject: &mut dyn FnMut(WriteStep) -> Result<()>,
) -> Value {
    if journal::clean(store, key, inject).is_err() {
        result["cleanupPending"] = json!(true);
    }
    result
}

pub(crate) fn pending_request(store: &Store, key: &str) -> Result<bool> {
    Ok(by_key(store, key)?.is_some())
}

pub(crate) fn pending_for_root(store: &Store, path: &Path) -> Result<Vec<String>> {
    journal::pending_for_root(store, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &[u8] = b"delay=1\r\nother=3\r\n#end\r\n";
    const AFTER: &[u8] = b"delay=2\r\nother=3\r\n#end\r\n";
    const DESCRIPTION: &[u8] = br#"{
        "title":"Demo","settings":"demo_settings.txt","version":"1.2.3",
        "options":[{"type":"slider","key":"delay","en":"Delay","min":1,"max":10,"step":1}]
    }"#;

    struct Fixture {
        _temp: tempfile::TempDir,
        config: PathBuf,
        library: PathBuf,
        values: PathBuf,
    }

    impl Fixture {
        fn new() -> Result<Self> {
            let fallback = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/settings-tests");
            let base = std::env::var_os("DIVECRATE_TEST_ROOT")
                .map(PathBuf::from)
                .unwrap_or(fallback);
            fs::create_dir_all(&base)?;
            let temp = tempfile::tempdir_in(base)?;
            let config = temp.path().join("config");
            let library = temp.path().join("library");
            let values = config.join("demo_settings.txt");
            fs::create_dir(&config)?;
            fs::write(config.join("demo_options.json"), DESCRIPTION)?;
            fs::write(&values, BEFORE)?;
            Ok(Self {
                _temp: temp,
                config,
                library,
                values,
            })
        }

        fn grant(&self, store: &Store) -> Result<Grant> {
            let panel = inspect(&self.config)?.pop().context("no synthetic panel")?;
            Grant::for_root(store, self.config.clone(), "demo", &panel.digest)
        }
    }

    fn edits() -> Vec<Edit> {
        vec![Edit {
            key: "delay".into(),
            value: "2".into(),
        }]
    }

    fn interrupt_after_truncate(store: &Store, grant: &Grant, key: &str) -> Result<()> {
        let result = grant.save_with(
            store,
            grant.revision(),
            edits(),
            key,
            Some(store.state.rev),
            &mut || Ok(()),
            &mut |step| {
                ensure!(
                    step != WriteStep::Truncated,
                    "synthetic interrupt after truncation"
                );
                Ok(())
            },
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("synthetic interrupt after truncation")
        );
        Ok(())
    }

    #[test]
    fn replaced_values_require_fresh_review_and_archive_only_the_old_attempt() -> Result<()> {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        interrupt_after_truncate(&store, &f.grant(&store)?, "replaced")?;
        fs::rename(&f.values, f.config.join("original-for-test"))?;
        let replacement = b"delay=4\r\nother=3\r\n#end\r\n";
        fs::write(&f.values, b"delay=4\r\n")?;
        let pending = by_key(&store, "replaced")?.unwrap();
        let operation = &pending.record.operation;
        let recover = |store: &Store, grant: &Grant, keep, key| {
            grant.recover_with(
                store,
                grant.revision(),
                operation,
                keep,
                Some((key, key)),
                &mut || Ok(()),
            )
        };
        let broken = f.grant(&store)?;
        assert_eq!(
            recover(&store, &broken, false, "damaged-preview")?["complete"],
            false
        );
        assert!(recover(&store, &broken, true, "damaged-keep").is_err());
        assert!(crate::settings::game_write_pending(&store)?);
        assert_eq!(fs::read(&f.values)?, b"delay=4\r\n");

        fs::write(&f.values, replacement)?;
        let first = f.grant(&store)?;
        let shown = recover(&store, &first, false, "preview-first")?;
        assert_eq!(shown["replacement"], true);
        assert_eq!(shown["complete"], true);
        assert_eq!(shown["differences"][0]["current"], "4");
        assert!(crate::settings::game_write_pending(&store)?);
        fs::rename(&f.values, f.config.join("first-replacement-for-test"))?;
        fs::write(&f.values, replacement)?;
        assert!(recover(&store, &first, true, "changed-after-preview").is_err());
        assert!(crate::settings::game_write_pending(&store)?);
        drop(store);

        let store = Store::open(&f.library, false)?;
        let fresh = f.grant(&store)?;
        assert!(recover(&store, &fresh, true, "keep-without-preview").is_err());
        let identity = platform::identity(&fsx::plain(&f.values, true)?)?;
        let stamp = fs::metadata(&f.values)?.modified()?;
        assert_eq!(
            recover(&store, &fresh, false, "preview-fresh")?["state"],
            "needsReview"
        );
        let retained = recover(&store, &fresh, true, "keep-fresh")?;
        assert_eq!(retained["state"], "retained");
        assert_eq!(retained["backupRetained"], true);
        assert_eq!(platform::identity(&fsx::plain(&f.values, true)?)?, identity);
        assert_eq!(fs::metadata(&f.values)?.modified()?, stamp);
        assert_eq!(fs::read(&f.values)?, replacement);
        assert!(
            fresh
                .save_with(
                    &store,
                    fresh.revision(),
                    edits(),
                    "need-new-permission",
                    Some(store.state.rev),
                    &mut || Ok(()),
                    &mut |_| unreachable!()
                )
                .is_err()
        );
        drop(store);

        let store = Store::open(&f.library, false)?;
        assert!(!crate::settings::game_write_pending(&store)?);
        assert_eq!(
            store.replay("replaced", &pending.intent)?,
            Some(retained.clone())
        );
        assert_eq!(store.replay("keep-fresh", "keep-fresh")?, Some(retained));
        let evidence: String = store.conn.query_row(
            "SELECT evidence FROM mod_settings_retained WHERE operation=?1",
            [operation],
            |row| row.get(0),
        )?;
        assert!(!evidence.contains("delay="));
        let mut backups = journal::lock_backups(&store, &pending.record)?;
        assert_eq!(backups.read()?, (BEFORE.to_vec(), AFTER.to_vec()));
        assert!(!f.grant(&store)?.recovery_only);
        Ok(())
    }

    #[test]
    fn replacement_cannot_claim_another_pending_write_or_changed_descriptors() -> Result<()> {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        interrupt_after_truncate(&store, &f.grant(&store)?, "first")?;
        let other = f.config.join("other_settings.txt");
        let desc = f.config.join("demo_options.json");
        fs::write(
            f.config.join("other_options.json"),
            std::str::from_utf8(DESCRIPTION)?.replace("demo_settings.txt", "other_settings.txt"),
        )?;
        fs::write(&other, BEFORE)?;
        let panels = inspect(&f.config)?;
        let panel = panels.iter().find(|panel| panel.id == "other").unwrap();
        let grant = Grant::for_root(&store, f.config.clone(), "other", &panel.digest)?;
        interrupt_after_truncate(&store, &grant, "second")?;
        fs::rename(&f.values, f.config.join("first-for-test"))?;
        fs::rename(&other, &f.values)?;
        fs::write(&f.values, AFTER)?;
        let panel = inspect(&f.config)?
            .into_iter()
            .find(|panel| panel.id == "demo")
            .unwrap();
        assert!(
            Grant::for_root(&store, f.config.clone(), "demo", &panel.digest)
                .err()
                .context("crossed source unexpectedly granted")?
                .to_string()
                .contains("另一项")
        );
        fs::rename(&f.values, other)?;
        fs::write(&f.values, AFTER)?;
        fs::write(
            desc,
            std::str::from_utf8(DESCRIPTION)?.replace("Demo", "Different"),
        )?;
        let panel = inspect(&f.config)?
            .into_iter()
            .find(|panel| panel.id == "demo")
            .unwrap();
        assert!(Grant::for_root(&store, f.config.clone(), "demo", &panel.digest).is_err());
        assert!(pending_request(&store, "first")? && pending_request(&store, "second")?);
        Ok(())
    }

    #[test]
    fn saves_with_same_handle_and_replays_without_workspace_revision() -> Result<()> {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        let grant = f.grant(&store)?;
        let rev = store.state.rev;
        let mut reader = fsx::plain(&f.values, true)?;
        let initial = platform::identity(&reader)?;
        let first = grant.save_with(
            &store,
            grant.revision(),
            edits(),
            "save-once",
            Some(rev),
            &mut || Ok(()),
            &mut |_| Ok(()),
        )?;
        assert_eq!(first["state"], "saved");
        assert_eq!(current(&mut reader)?, AFTER);
        assert_eq!(platform::identity(&reader)?, initial);
        assert_eq!(store.state.rev, rev);
        let repeat = grant.save_with(
            &store,
            grant.revision(),
            edits(),
            "save-once",
            Some(rev),
            &mut || Ok(()),
            &mut |_| unreachable!(),
        )?;
        assert_eq!(repeat, first);
        assert!(fs::read_dir(&f.library)?.all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".settings-recovery-")
        }));
        Ok(())
    }

    #[test]
    fn interrupted_edit_retains_unknown_bytes_and_recovers_a_complete_current_value() -> Result<()>
    {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        let grant = f.grant(&store)?;
        let error = grant
            .save_with(
                &store,
                grant.revision(),
                edits(),
                "interrupted",
                Some(store.state.rev),
                &mut || Ok(()),
                &mut |step| {
                    ensure!(step != WriteStep::Truncated, "synthetic interrupt");
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("synthetic interrupt"));
        assert!(fs::read(&f.values)?.is_empty());
        assert!(pending_request(&store, "interrupted")?);
        assert!(crate::settings::game_write_pending(&store)?);
        drop(store);
        let mut store = Store::open(&f.library, false)?;
        let err = crate::deploy::game::launch(&mut store).unwrap_err();
        assert!(err.to_string().starts_with("SETTINGS_RECOVERY_REQUIRED"));
        assert_eq!(
            crate::deploy::game::comparison(&mut store)?["settingsPending"],
            true
        );
        let grant = f.grant(&store)?;
        let panel = grant.inspect(&store)?;
        let operation = panel["pendingWrite"]["operationId"].as_str().unwrap();
        let inspected = grant.recover_with(
            &store,
            grant.revision(),
            operation,
            false,
            None,
            &mut || Ok(()),
        )?;
        assert_eq!(inspected["state"], "needsReview");
        assert_eq!(inspected["partial"], true);
        assert_eq!(inspected["differences"][0]["original"], "1");
        assert_eq!(inspected["differences"][0]["expected"], "2");
        assert_eq!(inspected["differences"][0]["currentReadable"], false);
        assert!(
            grant
                .recover_with(&store, grant.revision(), operation, true, None, &mut || Ok(
                    ()
                ))
                .is_err()
        );
        fs::write(&f.values, b"delay=4\r\nother=3\r\n#end\r\n")?;
        let grant = f.grant(&store)?;
        let result = grant.recover_with(
            &store,
            grant.revision(),
            operation,
            true,
            Some(("recover", "keep")),
            &mut || Ok(()),
        )?;
        assert_eq!(result["state"], "retained");
        assert_eq!(fs::read(&f.values)?, b"delay=4\r\nother=3\r\n#end\r\n");
        assert!(!pending_request(&store, "interrupted")?);
        assert!(!crate::settings::game_write_pending(&store)?);
        assert_eq!(store.replay("recover", "keep")?, Some(result));
        Ok(())
    }

    #[test]
    fn journal_tracks_empty_backup_and_resumes_committed_cleanup_without_deleting_replacement()
    -> Result<()> {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        let grant = f.grant(&store)?;
        let rev = Some(store.state.rev);
        assert!(
            grant
                .save_with(
                    &store,
                    grant.revision(),
                    edits(),
                    "no-copy",
                    rev,
                    &mut || Ok(()),
                    &mut |step| {
                        ensure!(step != WriteStep::Registered, "synthetic interruption");
                        Ok(())
                    }
                )
                .is_err()
        );
        let unfinished = by_key(&store, "no-copy")?.unwrap();
        let result = grant.recover_with(
            &store,
            grant.revision(),
            &unfinished.record.operation,
            false,
            None,
            &mut || Ok(()),
        )?;
        assert_eq!(result["state"], "notCommitted");
        assert!(!pending_request(&store, "no-copy")?);
        assert!(
            grant
                .save_with(
                    &store,
                    grant.revision(),
                    edits(),
                    "one-copy",
                    rev,
                    &mut || Ok(()),
                    &mut |step| {
                        ensure!(
                            step != WriteStep::OriginalReserved,
                            "synthetic interruption"
                        );
                        Ok(())
                    }
                )
                .is_err()
        );
        let unfinished = by_key(&store, "one-copy")?.unwrap();
        assert_eq!(unfinished.stage, "preparing");
        assert_eq!(fs::read(&f.values)?, BEFORE);
        assert!(!crate::settings::game_write_pending(&store)?);
        let result = grant.recover_with(
            &store,
            grant.revision(),
            &unfinished.record.operation,
            false,
            None,
            &mut || Ok(()),
        )?;
        assert_eq!(result["state"], "notCommitted");
        assert!(!pending_request(&store, "one-copy")?);
        let result = grant.save_with(
            &store,
            grant.revision(),
            edits(),
            "cleanup",
            rev,
            &mut || Ok(()),
            &mut |step| {
                ensure!(
                    step != WriteStep::OriginalCleaned,
                    "synthetic interruption after first removal"
                );
                Ok(())
            },
        )?;
        assert_eq!(result["state"], "saved");
        assert_eq!(result["cleanupPending"], true);
        let cleanup = by_key(&store, "cleanup")?.unwrap();
        assert_eq!(cleanup.stage, "resolved");
        assert!(!crate::settings::game_write_pending(&store)?);
        let expected = f.library.join(format!(
            ".settings-recovery-{}.expected",
            cleanup.record.operation
        ));
        let retained = f.library.join("retained-fixture");
        fs::rename(&expected, &retained)?;
        fs::write(&expected, b"external replacement")?;
        drop(store);
        let store = Store::open(&f.library, false)?;
        let grant = f.grant(&store)?;
        let status = grant.recover_with(
            &store,
            grant.revision(),
            &cleanup.record.operation,
            false,
            None,
            &mut || Ok(()),
        )?;
        assert_eq!(status["cleanupPending"], true);
        assert_eq!(fs::read(&expected)?, b"external replacement");
        assert_eq!(fs::read(&f.values)?, AFTER);
        fs::remove_file(expected)?;
        let status = grant.recover_with(
            &store,
            grant.revision(),
            &cleanup.record.operation,
            false,
            None,
            &mut || Ok(()),
        )?;
        assert_eq!(status["state"], "cleaned");
        assert!(!pending_request(&store, "cleanup")?);
        assert_eq!(fs::read(&retained)?, AFTER);
        Ok(())
    }

    #[test]
    fn direct_settings_read_rejects_stale_binding_and_recovery_cannot_take_another_key()
    -> Result<()> {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        let first = f.grant(&store)?;
        let alternate = f.config.join("other_settings.txt");
        let description =
            std::str::from_utf8(DESCRIPTION)?.replace("demo_settings.txt", "other_settings.txt");
        fs::write(f.config.join("other_options.json"), description)?;
        fs::write(&alternate, BEFORE)?;
        let panels = inspect(&f.config)?;
        let other = panels.iter().find(|panel| panel.id == "other").unwrap();
        let second = Grant::for_root(&store, f.config.clone(), "other", &other.digest)?;
        let rev = Some(store.state.rev);
        for (source, key) in [(&first, "pending-a"), (&second, "pending-b")] {
            assert!(
                source
                    .save_with(
                        &store,
                        source.revision(),
                        edits(),
                        key,
                        rev,
                        &mut || Ok(()),
                        &mut |step| {
                            ensure!(step != WriteStep::Prepared, "synthetic interruption");
                            Ok(())
                        }
                    )
                    .is_err()
            );
        }
        let a = by_key(&store, "pending-a")?.unwrap();
        let result = first.recover_with(
            &store,
            first.revision(),
            &a.record.operation,
            false,
            Some(("pending-b", "other intent")),
            &mut || Ok(()),
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .starts_with("RESULT_UNKNOWN")
        );
        assert!(pending_request(&store, "pending-a")? && pending_request(&store, "pending-b")?);
        fs::write(&f.values, AFTER)?;
        let err = first.inspect(&store).unwrap_err();
        assert!(
            err.to_string().starts_with("SETTINGS_SOURCE_CHANGED"),
            "{err:#}"
        );
        assert_eq!(fs::read(alternate)?, BEFORE);
        Ok(())
    }

    #[test]
    fn competing_writer_duplicate_claim_and_duplicate_keys_are_refused() -> Result<()> {
        let f = Fixture::new()?;
        let store = Store::open(&f.library, true)?;
        let grant = f.grant(&store)?;
        let blocking = OpenOptions::new().write(true).open(&f.values)?;
        let rev = Some(store.state.rev);
        let err = grant
            .save_with(
                &store,
                grant.revision(),
                edits(),
                "busy",
                rev,
                &mut || Ok(()),
                &mut |_| Ok(()),
            )
            .unwrap_err();
        assert!(err.to_string().contains("SETTINGS_BUSY"), "{err:#}");
        drop(blocking);
        let mut duplicates = edits();
        duplicates.extend(edits());
        assert!(
            grant
                .save_with(
                    &store,
                    grant.revision(),
                    duplicates,
                    "duplicate",
                    rev,
                    &mut || Ok(()),
                    &mut |_| Ok(())
                )
                .is_err()
        );
        fs::write(f.config.join("other_options.json"), DESCRIPTION)?;
        let err = grant
            .save_with(
                &store,
                grant.revision(),
                edits(),
                "two",
                rev,
                &mut || Ok(()),
                &mut |_| Ok(()),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("SETTINGS_TARGET_MISMATCH"),
            "{err:#}"
        );
        assert_eq!(fs::read(&f.values)?, BEFORE);
        Ok(())
    }
}
