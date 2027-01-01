use super::{backend, process, *};
use crate::arsenal::{self, AdoptionProjection, Migration};

pub(crate) struct Adoption {
    migration: Box<Migration>,
    profile_id: String,
    proof: Proof,
    revision: u64,
    until: Instant,
}

pub(crate) struct Handoff {
    target: String,
    revision: u64,
    until: Instant,
    digest: String,
}

pub(crate) fn preview_handoff(store: &Store) -> Result<(Handoff, Value)> {
    let target = Game::open(store)?;
    let record = target.load(store)?;
    let _lock = target.lock(&record)?;
    process::require_closed()?;
    let (digest, files) = verify_handoff(store, &target, &record)?;
    Ok((
        Handoff {
            target: target.id().to_owned(),
            revision: store.state.rev,
            until: Instant::now() + TTL,
            digest,
        },
        json!({"location":fsx::display(target.root()),"files":files}),
    ))
}

pub(crate) fn commit_handoff(
    store: &Store,
    pending: Handoff,
    key: &str,
    intent: &str,
) -> Result<Value> {
    ensure!(
        pending.revision == store.state.rev && pending.until > Instant::now(),
        "STALE_PLAN 交还预览已过期，请重新核对。"
    );
    let target = Game::open(store)?;
    ensure!(
        pending.target == target.id(),
        "TARGET_CHANGED 游戏安装已更换"
    );
    let mut record = target.load(store)?;
    {
        let _lock = target.lock(&record)?;
        process::require_closed()?;
        ensure!(
            verify_handoff(store, &target, &record)?.0 == pending.digest,
            "STALE_PLAN 交还预览之后文件或目标已变化"
        );
        process::require_closed()?;
        super::release::begin_handoff(store, &target, &mut record, key, intent)?;
    }
    super::release::run(store, key, intent)
}

fn verify_handoff(store: &Store, target: &Game, record: &Record) -> Result<(String, usize)> {
    ensure!(
        record.pending.is_none() && record.releasing.is_none(),
        "RECOVERY_REQUIRED 请先核对中断的部署"
    );
    backend::require_empty(&target.stage())?;
    backend::require_empty(&target.undo())?;
    let (saved, origin) = verify_handoff_files(store, target, record, &mut || Ok(()))?;
    let digest = model::digest(&(
        target.id(),
        target.evidence(),
        &saved.id,
        &saved.files,
        origin,
    ))?;
    Ok((digest, saved.files.len()))
}

pub(super) fn verify_handoff_files<'a>(
    store: &Store,
    target: &Game,
    record: &'a Record,
    guard: &mut dyn FnMut() -> Result<()>,
) -> Result<(&'a Receipt, &'a OriginalDeployment)> {
    target.verify_installation(store, record)?;
    let origin = record
        .origin
        .as_ref()
        .context("ARSENAL_HANDOFF 当前没有接续记录")?;
    let saved = record
        .active
        .as_ref()
        .context("ARSENAL_HANDOFF 请先还原接手前的文件")?;
    ensure!(
        originals_restored(record),
        "ARSENAL_HANDOFF 请先还原接手前的文件，再交还管理"
    );
    let data = target.data();
    let drift = || {
        if record.handoff_pending {
            "ARSENAL_HANDOFF 原文件已变化，已保留接续记录。请将原件放回原路径并恢复原内容后再试。相同内容的其他副本不能替代原件。"
        } else {
            "ARSENAL_HANDOFF 原文件不完整或发生变化，无法交还管理。"
        }
    };
    verify_installed_names(&data, &saved.files).with_context(drift)?;
    let mut inspector = backend::Inspector::default();
    let mut modified = BTreeMap::new();
    for (name, file) in &saved.files {
        let path = data.join(name);
        let timestamp = fsx::plain(&path, true)
            .and_then(|file| Ok(file.metadata()?.modified()?))
            .with_context(drift)?;
        inspector
            .owned(&path, file)
            .with_context(|| format!("{name} 的身份或内容不同"))
            .with_context(drift)?;
        modified.insert(name.to_owned(), timestamp);
    }
    inspector.finish().with_context(drift)?;
    guard()?;
    target.verify_installation(store, record)?;
    verify_installed(&data, &saved.files, Some(&modified)).with_context(drift)?;
    Ok((saved, origin))
}

pub(super) fn originals_restored(record: &Record) -> bool {
    record
        .origin
        .as_ref()
        .zip(record.active.as_ref())
        .is_some_and(|(origin, saved)| {
            saved.files.len() == origin.files.len()
                && saved.files.iter().all(|(name, file)| {
                    origin.files.get(name).is_some_and(|original| {
                        original == &file.wanted && file.wanted.mode == Mode::Copy
                    })
                })
        })
}

#[derive(Clone, PartialEq, Eq, Serialize)]
struct Proof {
    target: String,
    game: String,
    source: String,
    profile: DeployedProfile,
    files: BTreeMap<String, Owned>,
    modified: BTreeMap<String, std::time::SystemTime>,
    swapped_loader: bool,
}

impl Adoption {
    pub(crate) fn view(&self) -> Value {
        json!({
            "profileName": self.proof.profile.name,
            "files": self.proof.files.len(),
            "swappedLoader": self.proof.swapped_loader,
        })
    }
}

pub(crate) fn preview(
    store: &mut Store,
    migration: Box<Migration>,
    profile_id: String,
) -> Result<(Adoption, Value)> {
    let target = Game::open(store)?;
    let record = target.load(store)?;
    ready(&record)?;
    process::require_closed()?;
    let lock = record
        .layout
        .as_ref()
        .map(|_| target.lock(&record))
        .transpose()?;
    let projection = arsenal::adoption_projection(store, &migration, &profile_id)?;
    let proof = verify(store, &target, &record, &projection)?;
    drop(lock);
    let pending = Adoption {
        migration,
        profile_id,
        proof,
        revision: store.state.rev,
        until: Instant::now() + TTL,
    };
    let mut summary = pending.view();
    summary["location"] = json!(fsx::display(target.root()));
    Ok((pending, summary))
}

fn ready(record: &Record) -> Result<()> {
    ensure!(
        record.pending.is_none()
            && record.releasing.is_none()
            && record.active.is_none()
            && record.origin.is_none(),
        "IN_USE 只可接续本资料库尚未管理的游戏部署"
    );
    Ok(())
}

pub(crate) fn commit(
    store: &mut Store,
    pending: Adoption,
    key: &str,
    intent: &str,
) -> Result<Value> {
    ensure!(
        pending.revision == store.state.rev && pending.until > Instant::now(),
        "STALE_PLAN 接续预览已过期，请重新核对。"
    );
    let target = Game::open(store)?;
    ensure!(
        pending.proof.target == target.id() && pending.proof.game == target.evidence(),
        "STALE_PLAN 已确认的游戏安装发生变化。"
    );
    let mut record = target.load(store)?;
    ready(&record)?;
    let projection = arsenal::adoption_projection(store, &pending.migration, &pending.profile_id)?;
    process::require_closed()?;
    if record.layout.is_none() {
        // The installation gets an exclusive control directory. No existing MOD
        // file is opened for writing or moved during adoption.
        target.verify(store, &record)?;
        verify_installed(
            &target.data(),
            &pending.proof.files,
            Some(&pending.proof.modified),
        )?;
        target.initialize(store, &mut record, &mut process::require_closed)?;
    }
    let _lock = target.lock(&record)?;
    let actual = verify(store, &target, &record, &projection)?;
    ensure!(
        actual == pending.proof,
        "STALE_PLAN 文件、位置或 Arsenal 来源已变化，请重新核对。"
    );
    pending.migration.verify_snapshot(store)?;
    process::require_closed()?;
    record_origin(store, &target, &mut record, actual, key, intent)
}

fn record_origin(
    store: &Store,
    target: &Game,
    record: &mut Record,
    proof: Proof,
    key: &str,
    intent: &str,
) -> Result<Value> {
    target.verify(store, record)?;
    ready(record)?;
    let profile = Some(proof.profile.clone());
    let receipt_id = model::id();
    record.origin = Some(OriginalDeployment {
        source: proof.source,
        profile: proof.profile,
        files: proof
            .files
            .iter()
            .map(|(name, file)| (name.clone(), file.wanted.clone()))
            .collect(),
    });
    let count = proof.files.len();
    record.active = Some(Receipt {
        id: receipt_id.clone(),
        previous: None,
        files: proof.files,
        profile,
    });
    let result = json!({"receiptId":receipt_id,"files":count,"adopted":true,"swappedLoader":proof.swapped_loader});
    let tx = store.conn.unchecked_transaction()?;
    ensure!(
        tx.execute(
            "UPDATE game_deploy_target SET record=?1 WHERE selected=1 AND id=?2",
            params![serde_json::to_string(record)?, target.id()]
        )? == 1,
        "TARGET_CHANGED 目标已经更换"
    );
    remember_request(&tx, store.state.rev, key, intent, &result)?;
    tx.commit()?;
    Ok(result)
}

fn verify(
    store: &Store,
    target: &Game,
    record: &Record,
    projection: &AdoptionProjection,
) -> Result<Proof> {
    target.verify(store, record)?;
    if record.layout.is_some() {
        backend::require_empty(&target.stage())?;
        backend::require_empty(&target.undo())?;
    }
    let actual_paths = patch_inventory(&target.data())?;
    let variants = variants(&projection.plan.actions, projection.loader.as_deref())?;
    let eligible = variants
        .iter()
        .filter(|(_, expected)| actual_paths.keys().eq(expected.keys()))
        .collect::<Vec<_>>();
    if eligible.is_empty() {
        let (_, expected) = variants
            .iter()
            .min_by_key(|(_, expected)| {
                actual_paths
                    .keys()
                    .filter(|name| !expected.contains_key(*name))
                    .count()
                    + expected
                        .keys()
                        .filter(|name| !actual_paths.contains_key(*name))
                        .count()
            })
            .unwrap();
        let extra = actual_paths
            .keys()
            .find(|name| !expected.contains_key(*name))
            .map(String::as_str);
        let missing = expected
            .keys()
            .find(|name| !actual_paths.contains_key(*name))
            .map(String::as_str);
        anyhow::bail!(
            "FOREIGN_TARGET 补丁清单不完全一致。额外：{}。缺少：{}。",
            extra.unwrap_or("无"),
            missing.unwrap_or("无")
        );
    }
    let mut observed = BTreeMap::new();
    for (name, path) in actual_paths {
        let path = fsx::local_existing(&path, false)
            .context("FOREIGN_TARGET 补丁位置或类型不可安全核对")?;
        let file = fsx::plain(&path, true)
            .with_context(|| format!("FOREIGN_TARGET {name} 必须是单链接的普通文件"))?;
        let meta = file.metadata()?;
        let identity = fsx::file_id(&file)?.into();
        let size = meta.len();
        let modified = meta.modified()?;
        ensure!(
            eligible
                .iter()
                .any(|(_, expected)| expected[&name].size == size),
            "FOREIGN_TARGET {name} 的大小与来源不同。"
        );
        let hash = fsx::hash_to(file.try_clone()?, std::io::sink(), size)?;
        let after = file.metadata()?;
        ensure!(
            after.len() == size
                && after.modified()? == modified
                && backend::file_key(&path)? == identity
                && fsx::file_id(&file)?.links == 1,
            "DRIFT_CHANGED {name} 在核对期间发生变化。"
        );
        observed.insert(name, (identity, Data { hash, size }, modified));
    }
    let matched = eligible
        .into_iter()
        .filter(|(_, expected)| {
            observed.iter().all(|(name, (_, data, _))| {
                expected[name].sha256 == data.hash && expected[name].size == data.size
            })
        })
        .collect::<Vec<_>>();
    if matched.is_empty() {
        let first = observed
            .iter()
            .find(|(name, (_, data, _))| {
                !variants.iter().any(|(_, expected)| {
                    expected.get(*name).is_some_and(|action| {
                        action.sha256 == data.hash && action.size == data.size
                    })
                })
            })
            .map_or("补丁文件组", |(name, _)| name);
        anyhow::bail!("FOREIGN_TARGET {first} 与 Arsenal 上次部署记录的内容不同。");
    }
    ensure!(
        matched.len() == 1,
        "FOREIGN_TARGET 无法唯一确认来源补丁的组和编号。"
    );
    let (swapped_loader, expected) = matched[0];
    let mut inspector = backend::Inspector::default();
    let mut files = BTreeMap::new();
    let mut modified = BTreeMap::new();
    for (name, (identity, data, stamp)) in observed {
        let action = expected[&name];
        let source = backend::file_key(&store.object(&data.hash)?)?;
        ensure!(
            source != identity,
            "FOREIGN_TARGET 游戏里的 {name} 不是独立副本。"
        );
        let wanted = Desired {
            data,
            mode: Mode::Copy,
            source,
            build: action.build_id.clone(),
            path_in_build: action.source.clone(),
        };
        inspector.object(store, &wanted)?;
        modified.insert(name.clone(), stamp);
        files.insert(name, Owned { wanted, identity });
    }
    inspector.finish()?;
    target.verify(store, record)?;
    verify_installed(&target.data(), &files, Some(&modified))?;
    Ok(Proof {
        target: target.id().to_owned(),
        game: target.evidence().to_owned(),
        source: projection.source.clone(),
        profile: DeployedProfile {
            id: projection.plan.profile_id.clone(),
            name: projection.plan.profile_name.clone(),
        },
        files,
        modified,
        swapped_loader: *swapped_loader,
    })
}

fn patch_inventory(data: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut names = BTreeMap::new();
    for entry in fs::read_dir(data)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("FOREIGN_TARGET 游戏数据有无法核对的名称"))?;
        if !name.to_ascii_lowercase().contains(".patch") {
            continue;
        }
        let (archive, index, suffix) = filename_parts(&name)
            .with_context(|| format!("FOREIGN_TARGET 补丁名称不规范：{name}"))?;
        ensure!(
            name == format!("{archive}.patch_{index}{suffix}"),
            "FOREIGN_TARGET 补丁名称不规范：{name}"
        );
        names.insert(name, entry.path());
    }
    Ok(names)
}

pub(super) fn verify_installed_names(data: &Path, owned: &BTreeMap<String, Owned>) -> Result<()> {
    verify_installed(data, owned, None)
}

fn verify_installed(
    data: &Path,
    owned: &BTreeMap<String, Owned>,
    modified: Option<&BTreeMap<String, std::time::SystemTime>>,
) -> Result<()> {
    let paths = patch_inventory(data)?;
    ensure!(
        paths.keys().eq(owned.keys()),
        "FOREIGN_TARGET 游戏内的补丁清单发生变化。"
    );
    for (name, path) in paths {
        let handle = fsx::plain(&path, true)?;
        ensure!(
            Key::from(fsx::file_id(&handle)?) == owned[&name].identity,
            "DRIFT_CHANGED {name} 已被替换或不再是独立副本。"
        );
        let meta = handle.metadata()?;
        ensure!(
            meta.len() == owned[&name].wanted.data.size
                && modified
                    .is_none_or(|times| meta.modified().is_ok_and(|stamp| stamp == times[&name])),
            "DRIFT_CHANGED {name} 在核对后发生变化。"
        );
    }
    Ok(())
}

type OutputMap<'a> = BTreeMap<String, &'a plan::Action>;

fn variants<'a>(
    actions: &'a [plan::Action],
    loader: Option<&str>,
) -> Result<Vec<(bool, OutputMap<'a>)>> {
    let exact = actions
        .iter()
        .map(|action| (action.output.clone(), action))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        !exact.is_empty() && exact.len() == actions.len(),
        "ARSENAL_HANDOFF 来源清单为空或存在重复输出"
    );
    let mut alternatives = vec![(false, exact)];
    let Some(loader) = loader else {
        return Ok(alternatives);
    };
    let loader_groups = actions
        .iter()
        .filter(|action| {
            action.mod_id == loader
                && filename_parts(&action.output).is_some_and(|(_, _, suffix)| suffix.is_empty())
        })
        .collect::<Vec<_>>();
    if let [first, second] = &loader_groups[..] {
        let (left, a, _) = filename_parts(&first.output).unwrap();
        let (right, b, _) = filename_parts(&second.output).unwrap();
        if left != right
            || a == b
            || !matches!(
                (
                    first.source.split('/').next(),
                    second.source.split('/').next()
                ),
                (Some("Addon"), Some("MDL3")) | (Some("MDL3"), Some("Addon"))
            )
        {
            return Ok(alternatives);
        }
        let mut swapped = BTreeMap::new();
        for action in actions {
            let mut name = action.output.clone();
            if action.mod_id == loader {
                let (archive, index, suffix) =
                    filename_parts(&action.output).context("ARSENAL_HANDOFF 来源名称无效")?;
                ensure!(
                    archive == left && (index == a || index == b),
                    "ARSENAL_HANDOFF 加载器补丁组不能唯一核实"
                );
                name = format!("{archive}.patch_{}{suffix}", if index == a { b } else { a });
            }
            ensure!(
                swapped.insert(name, action).is_none(),
                "ARSENAL_HANDOFF 加载器重排后的文件名称重复"
            );
        }
        alternatives.push((true, swapped));
    }
    Ok(alternatives)
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::*;
    use crate::deploy::tests::contains_error;

    fn projection(fixture: &mut Fixture) -> Result<AdoptionProjection> {
        Ok(AdoptionProjection {
            plan: plan::compute(&mut fixture.store)?,
            source: "synthetic-last-deployment".into(),
            loader: None,
        })
    }

    #[test]
    fn preview_rejects_missing_extra_changed_noncanonical_and_linked_files() -> Result<()> {
        let mut fixture = Fixture::new()?;
        let projection = projection(&mut fixture)?;
        let target = Game::open(&fixture.store)?;
        let record = target.load(&fixture.store)?;
        let run = || verify(&fixture.store, &target, &record, &projection);
        let game_path = fixture.patch();
        let object = fixture.store.object(&projection.plan.actions[0].sha256)?;
        contains_error(run(), "FOREIGN_TARGET");
        fs::hard_link(&object, &game_path)?;
        contains_error(run(), "单链接");
        fs::remove_file(&game_path)?;
        fs::copy(&object, &game_path)?;
        let unexpected = fixture.game.join("data/1234567890123456.patch_0");
        fs::write(&unexpected, b"extra")?;
        contains_error(run(), "额外");
        fs::remove_file(unexpected)?;
        let odd = fixture.game.join("data/9ba626afa44a3aa3.patch_00");
        fs::rename(&game_path, &odd)?;
        contains_error(run(), "名称不规范");
        fs::rename(&odd, &game_path)?;
        let mut altered = fs::read(&game_path)?;
        altered[0] ^= 1;
        fs::write(&game_path, &altered)?;
        contains_error(run(), "内容不同");
        assert!(!target.work().exists());
        Ok(())
    }

    #[test]
    fn adoption_records_without_replacing_then_switches_restores_and_returns_a_copy() -> Result<()>
    {
        let mut fixture = Fixture::new()?;
        let projection = projection(&mut fixture)?;
        let target = Game::open(&fixture.store)?;
        let mut record = target.load(&fixture.store)?;
        let original = fixture.store.object(&projection.plan.actions[0].sha256)?;
        fs::copy(original, fixture.patch())?;
        let identity = backend::file_key(&fixture.patch())?;
        let contents = fs::read(fixture.patch())?;
        let proof = verify(&fixture.store, &target, &record, &projection)?;
        assert!(!target.work().exists());
        target.initialize(&fixture.store, &mut record, &mut || Ok(()))?;
        {
            let _lock = target.lock(&record)?;
            let fresh = verify(&fixture.store, &target, &record, &projection)?;
            assert!(proof == fresh);
            record_origin(
                &fixture.store,
                &target,
                &mut record,
                fresh,
                "adopt",
                "adopt",
            )?;
        }
        assert_eq!(fs::read(fixture.patch())?, contents);
        assert_eq!(backend::file_key(&fixture.patch())?, identity);
        assert_eq!(fixture.store.replay("adopt", "adopt")?.unwrap()["files"], 1);
        assert!(fixture.store.replay("adopt", "different").is_err());
        assert!(ready(&record).is_err());
        let mut fixture = fixture.reopen()?;
        assert_eq!(status(&fixture.store)?["originalsRestored"], true);
        let original_build = fixture
            .store
            .state
            .work(&fixture.first)?
            .selected
            .build_id
            .clone();
        fixture.switch(Some(fixture.second.clone()))?;
        let applied = fixture.preview(Operation::Apply)?;
        fixture.apply(applied)?;
        assert_eq!(status(&fixture.store)?["originalsRestored"], false);
        assert_ne!(fs::read(fixture.patch())?, contents);
        contains_error(protect_build(&fixture.store, &original_build), "IN_USE");
        let target = Game::open(&fixture.store)?;
        contains_error(
            verify_handoff(&fixture.store, &target, &target.load(&fixture.store)?),
            "请先还原",
        );
        let restore = fixture.preview(Operation::RestoreOrigin)?;
        assert_eq!(restore.summary()["operation"], "restoreOrigin");
        fixture.apply(restore)?;
        assert_eq!(status(&fixture.store)?["originalsRestored"], true);
        assert_eq!(fs::read(fixture.patch())?, contents);
        let target = Game::open(&fixture.store)?;
        let mut record = target.load(&fixture.store)?;
        assert_eq!(verify_handoff(&fixture.store, &target, &record)?.1, 1);
        let restored_id = backend::file_key(&fixture.patch())?;
        {
            let _lock = target.lock(&record)?;
            super::super::release::begin_handoff(
                &fixture.store,
                &target,
                &mut record,
                "handoff",
                "handoff",
            )?;
        }
        assert!(pending_request(&fixture.store, "handoff")?);
        contains_error(fixture.store.replay("handoff", "other"), "RESULT_UNKNOWN");
        let saved_file = fixture.game.join("kept-original-for-test");
        fs::rename(fixture.patch(), &saved_file)?;
        fs::copy(&saved_file, fixture.patch())?;
        let fixture = fixture.reopen()?;
        contains_error(
            super::super::release::release(&fixture.store, "blocked", "blocked", &mut || Ok(())),
            "原文件已变化",
        );
        assert_eq!(
            stored(&fixture.store)?.unwrap().record.releasing,
            Some(ReleaseStatus::Planned)
        );
        assert!(pending_request(&fixture.store, "handoff")?);
        assert!(target.work().exists());
        assert_eq!(fs::read(fixture.patch())?, contents);
        fs::remove_file(fixture.patch())?;
        fs::rename(saved_file, fixture.patch())?;

        let tomb = fixture
            .game
            .join(format!(".divecrate-release-{}", target.id()));
        let mut altered = contents.clone();
        altered[0] ^= 1;
        let mut changed = false;
        contains_error(
            super::super::release::release(&fixture.store, "too-late", "too-late", &mut || {
                if !changed && !target.work().exists() && !tomb.exists() {
                    fs::write(fixture.patch(), &altered)?;
                    changed = true;
                }
                Ok(())
            }),
            "原文件已变化",
        );
        assert!(changed);
        assert!(pending_request(&fixture.store, "handoff")?);
        let fixture = fixture.reopen()?;
        let still = stored(&fixture.store)?.unwrap().record;
        assert_eq!(still.releasing, Some(ReleaseStatus::Cleaning));
        assert!(still.origin.is_some());
        contains_error(
            super::super::release::release(
                &fixture.store,
                "blocked-again",
                "blocked-again",
                &mut || Ok(()),
            ),
            "原文件已变化",
        );
        assert_eq!(fs::read(fixture.patch())?, altered);
        fs::write(fixture.patch(), &contents)?;
        super::super::release::release(&fixture.store, "finish", "finish", &mut || Ok(()))?;
        assert_eq!(
            fixture.store.replay("handoff", "handoff")?.unwrap()["released"],
            true
        );
        assert_eq!(
            fixture.store.replay("finish", "finish")?.unwrap()["released"],
            true
        );
        assert_eq!(fs::read(fixture.patch())?, contents);
        assert_eq!(backend::file_key(&fixture.patch())?, restored_id);
        assert!(stored(&fixture.store)?.is_none());
        protect_build(&fixture.store, &original_build)?;
        Ok(())
    }

    #[test]
    fn only_the_known_loader_complete_groups_get_an_alternative_order() -> Result<()> {
        let source = |name: &str, output: &str, mod_id: &str| plan::Action {
            output: output.into(),
            source: name.into(),
            mod_id: mod_id.into(),
            build_id: "demo".into(),
            mod_name: mod_id.into(),
            sha256: name.into(),
            size: 1,
        };
        let actions = vec![
            source("Normal/a", "9ba626afa44a3aa3.patch_0", "normal"),
            source("Addon/a", "9ba626afa44a3aa3.patch_1", "mdl"),
            source("Addon/a.stream", "9ba626afa44a3aa3.patch_1.stream", "mdl"),
            source(
                "Addon/a.gpu",
                "9ba626afa44a3aa3.patch_1.gpu_resources",
                "mdl",
            ),
            source("MDL3/a", "9ba626afa44a3aa3.patch_2", "mdl"),
            source("MDL3/a.stream", "9ba626afa44a3aa3.patch_2.stream", "mdl"),
        ];
        assert_eq!(variants(&actions, None)?.len(), 1);
        let alternatives = variants(&actions, Some("mdl"))?;
        assert_eq!(alternatives.len(), 2);
        let map = &alternatives[1].1;
        assert!(!map.contains_key("9ba626afa44a3aa3.patch_1.gpu_resources"));
        assert_eq!(
            map["9ba626afa44a3aa3.patch_2.gpu_resources"].source,
            "Addon/a.gpu"
        );
        assert_eq!(map["9ba626afa44a3aa3.patch_1"].source, "MDL3/a");
        assert_eq!(map["9ba626afa44a3aa3.patch_0"].source, "Normal/a");
        Ok(())
    }
}
