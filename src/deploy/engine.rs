use super::backend::{self, Inspector};
use super::*;
use std::fs;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Recovery {
    Idle,
    RolledBack,
    Committed,
}

#[cfg(test)]
pub(super) fn apply(
    store: &mut Store,
    trial: &dyn Target,
    approved: Preview,
    run: Hook<'_>,
) -> Result<Outcome> {
    apply_request(store, trial, approved, None, run)
}

pub(super) fn apply_request(
    store: &mut Store,
    trial: &dyn Target,
    approved: Preview,
    request: Option<DeploymentRequest>,
    run: Hook<'_>,
) -> Result<Outcome> {
    let mut record = trial.load(store)?;
    let _lock = trial.lock(&record)?;
    let fresh = preflight(store, trial, &record, &approved)?;
    apply_locked(store, trial, &mut record, fresh, request, run)
}

pub(super) fn preflight(
    store: &mut Store,
    trial: &dyn Target,
    record: &Record,
    approved: &Preview,
) -> Result<Preview> {
    ensure!(
        record.pending.is_none(),
        "RECOVERY_REQUIRED 先检查未结束的部署"
    );
    ensure!(
        approved.target == trial.id()
            && approved.rev == store.state.rev
            && approved.until > Instant::now()
            && approved.base == record.active.as_ref().map(|r| r.id.clone()),
        "STALE_PLAN 目标、前驱、资料库版本或计划有效期已变化"
    );
    let fresh = preview_locked(
        store,
        trial,
        record,
        approved.operation,
        approved.policy.clone(),
    )?;
    ensure!(
        fresh.digest == approved.digest,
        "STALE_PLAN 现场数据、文件方式或可用归属已变化"
    );
    let free = backend::available(&trial.data())?;
    ensure!(
        fresh
            .policy
            .available_bound
            .map_or(free, |bound| free.min(bound))
            >= fresh.stats.peak_bytes,
        "DISK_SPACE 目标所在磁盘的可用空间不足"
    );
    Ok(fresh)
}

fn apply_locked(
    store: &Store,
    trial: &dyn Target,
    record: &mut Record,
    fresh: Preview,
    request: Option<DeploymentRequest>,
    run: Hook<'_>,
) -> Result<Outcome> {
    let mut old = record
        .active
        .as_ref()
        .map(|r| r.files.clone())
        .unwrap_or_default();
    if !fresh.stats.profile_update
        && old.len() == fresh.desired.len()
        && fresh
            .desired
            .iter()
            .all(|(name, desired)| old.get(name).is_some_and(|item| item.wanted == *desired))
    {
        return Ok(Outcome {
            receipt: fresh.base,
            no_op: true,
            cleanup_pending: false,
            stats: fresh.stats,
        });
    }
    let mut retention = BTreeMap::new();
    let mut changes = Vec::new();
    for (name, wanted) in fresh.desired {
        let previous = old.remove(&name);
        if previous
            .as_ref()
            .is_some_and(|old| same_payload(old, &wanted))
        {
            retention.insert(name, wanted);
        } else {
            changes.push(change(name, previous, Some(wanted)));
        }
    }
    changes.extend(
        old.into_iter()
            .map(|(name, item)| change(name, Some(item), None)),
    );
    let operation = model::id();
    record.pending = Some(Journal {
        operation: operation.clone(),
        predecessor: fresh.base,
        changes,
        retention,
        foreigners: fresh.foreigners,
        rolling_back: false,
        request,
        stats: fresh.stats,
        profile: fresh.profile,
    });

    // A busy gate may terminate before preparation. Nothing below writes data until
    // the journal and concrete filesystem evidence have been established.
    run(Point::Guard)?;
    trial.save(store, record)?;
    let execution = run(Point::Prepared).and_then(|()| execute(store, trial, record, run));
    if let Err(error) = execution {
        if error.is::<Interrupted>() || error.is::<Running>() {
            return Err(error);
        }
        // Calling save can fail after the commit boundary becomes uncertain.
        // The persisted receipt, never the in-memory proposal, decides recovery.
        *record = trial
            .load(store)
            .context("NEEDS_ATTENTION 无法确认部署回执是否已经提交")?;
        let committed = record
            .active
            .as_ref()
            .is_some_and(|receipt| receipt.id == operation);
        recover_locked(store, trial, record, run)
            .context("NEEDS_ATTENTION 没有足够证据安全撤回部署")?;
        if committed {
            return Ok(Outcome {
                receipt: Some(operation),
                no_op: false,
                cleanup_pending: false,
                stats: fresh.stats,
            });
        }
        return Err(error);
    }
    if let Err(error) = run(Point::AfterCommit) {
        if error.is::<Interrupted>() {
            return Err(error);
        }
        return Ok(Outcome {
            receipt: Some(operation),
            no_op: false,
            cleanup_pending: true,
            stats: fresh.stats,
        });
    }
    let cleanup_pending = match recover_locked(store, trial, record, run) {
        Ok(_) => false,
        Err(error) if error.is::<Interrupted>() => return Err(error),
        Err(_) => true,
    };
    Ok(Outcome {
        receipt: Some(operation),
        no_op: false,
        cleanup_pending,
        stats: fresh.stats,
    })
}

fn change(name: String, old: Option<Owned>, wanted: Option<Desired>) -> Move {
    Move {
        name,
        old,
        wanted,
        staged: None,
        stage_intent: false,
        copy_identity: None,
        old_intent: false,
        new_intent: false,
    }
}

fn pending(record: &Record) -> Result<&Journal> {
    record
        .pending
        .as_ref()
        .context("CORRUPT_RECEIPT 缺少隔离部署日志")
}

fn step(record: &mut Record, index: usize) -> Result<&mut Move> {
    record
        .pending
        .as_mut()
        .and_then(|journal| journal.changes.get_mut(index))
        .context("CORRUPT_RECEIPT 隔离部署步骤不存在")
}

fn execute(store: &Store, trial: &dyn Target, record: &mut Record, run: Hook<'_>) -> Result<()> {
    for index in 0..pending(record)?.changes.len() {
        let change = step(record, index)?;
        let Some(wanted) = change.wanted.clone() else {
            continue;
        };
        let name = change.name.clone();
        let stage = owned_path(&trial.stage(), &name)?;
        change.stage_intent = true;
        trial.save(store, record)?;
        run(Point::StageIntent)?;
        trial.verify(store, record)?;
        let source = store.object(&wanted.data.hash)?;
        ensure!(
            backend::file_key(&source)? == wanted.source,
            "CORRUPT_OBJECT 源对象已被替换"
        );
        let identity = match wanted.mode {
            Mode::Link => {
                fs::hard_link(&source, &stage).map_err(link_error)?;
                backend::file_key(&stage)?
            }
            Mode::Copy => {
                let mut file = File::create_new(&stage)?;
                let identity = Key::from(fsx::file_id(&file)?);
                backend::sync_dir(&trial.stage())?;
                step(record, index)?.copy_identity = Some(identity);
                trial.save(store, record)?;
                run(Point::CopyOpened)?;
                let reader = fsx::plain(&source, false)?;
                ensure!(
                    Key::from(fsx::file_id(&reader)?) == wanted.source
                        && fsx::hash_to(reader, &mut file, wanted.data.size)? == wanted.data.hash,
                    "CORRUPT_OBJECT 复制期间源对象发生变化"
                );
                file.sync_all()?;
                identity
            }
        };
        let item = Owned { wanted, identity };
        backend::verify_one(&stage, &item)?;
        backend::sync_dir(&trial.stage())?;
        step(record, index)?.staged = Some(item);
        trial.save(store, record)?;
        run(Point::Staged)?;
    }
    inspect_pending(store, trial, record, false)?;

    let mut backup_order = (0..pending(record)?.changes.len())
        .filter(|&idx| pending(record).is_ok_and(|log| log.changes[idx].old.is_some()))
        .collect::<Vec<_>>();
    backup_order.sort_by(|&a, &b| {
        order(&pending(record).unwrap().changes[a].name, false)
            .cmp(&order(&pending(record).unwrap().changes[b].name, false))
    });
    for index in backup_order {
        let change = step(record, index)?;
        let old = change
            .old
            .clone()
            .context("CORRUPT_RECEIPT 旧归属证据缺失")?;
        let name = change.name.clone();
        change.old_intent = true;
        trial.save(store, record)?;
        run(Point::BeforeBackup)?;
        trial.verify(store, record)?;
        backend::move_owned(
            &owned_path(&trial.data(), &name)?,
            &owned_path(&trial.undo(), &name)?,
            &old,
            true,
        )?;
        run(Point::AfterBackup)?;
    }
    let mut publish_order = (0..pending(record)?.changes.len())
        .filter(|&idx| pending(record).is_ok_and(|log| log.changes[idx].staged.is_some()))
        .collect::<Vec<_>>();
    publish_order.sort_by(|&a, &b| {
        order(&pending(record).unwrap().changes[a].name, true)
            .cmp(&order(&pending(record).unwrap().changes[b].name, true))
    });
    for index in publish_order {
        let change = step(record, index)?;
        let staged = change
            .staged
            .clone()
            .context("CORRUPT_RECEIPT 暂存身份缺失")?;
        let name = change.name.clone();
        change.new_intent = true;
        trial.save(store, record)?;
        run(Point::BeforePublish)?;
        trial.verify(store, record)?;
        backend::move_owned(
            &owned_path(&trial.stage(), &name)?,
            &owned_path(&trial.data(), &name)?,
            &staged,
            false,
        )?;
        run(Point::AfterPublish)?;
    }
    run(Point::BeforeVerify)?;
    trial.verify(store, record)?;
    let physical = inspect_pending(store, trial, record, false)?;
    let journal = pending(record)?;
    let mut desired = BTreeMap::new();
    for (name, wanted) in &journal.retention {
        let physical = record
            .active
            .as_ref()
            .and_then(|receipt| receipt.files.get(name))
            .context("CORRUPT_RECEIPT 原有归属未记录同一保留路径")?;
        desired.insert(
            name.clone(),
            Owned {
                wanted: wanted.clone(),
                identity: physical.identity,
            },
        );
    }
    for (index, change) in journal.changes.iter().enumerate() {
        let facts = &physical[index];
        ensure!(
            facts.target_old.is_none()
                && facts.stage.is_none()
                && (change.wanted.is_some() == facts.target_new.is_some()),
            "DRIFT_CHANGED 隔离目标没有达成预期状态"
        );
        if let Some(item) = &facts.target_new {
            desired.insert(change.name.clone(), item.clone());
        }
    }
    let names = desired.keys().map(String::as_str).collect();
    ensure!(
        backend::foreigners(trial, &names, &names)? == journal.foreigners,
        "FOREIGN_TARGET 核对期间外部路径发生变化，停止提交"
    );
    run(Point::BeforeCommit)?;
    // Recheck evidence after the last user-observable boundary.
    trial.verify(store, record)?;
    ensure!(
        inspect_pending(store, trial, record, false)? == physical,
        "DRIFT_CHANGED 提交前目标发生变化"
    );
    ensure!(
        backend::foreigners(trial, &names, &names)? == journal.foreigners,
        "FOREIGN_TARGET 提交前外部路径发生变化"
    );
    record.active = Some(Receipt {
        id: journal.operation.clone(),
        previous: journal.predecessor.clone(),
        files: desired,
        profile: journal.profile.clone(),
    });
    trial.save(store, record)
}

fn link_error(error: std::io::Error) -> anyhow::Error {
    let code = error.raw_os_error();
    #[cfg(windows)]
    let unsupported = matches!(code, Some(1 | 17 | 50 | 1142));
    let prior = if unsupported {
        "LINK_CAPABILITY_CHANGED 原硬链接计划已失效，请重新确认复制方案"
    } else {
        "LINK_FAILED 无法安全建立硬链接，未采用备用复制"
    };
    anyhow::Error::new(error).context(prior)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Physical {
    target_old: Option<Owned>,
    target_new: Option<Owned>,
    stage: Option<Owned>,
    undo: Option<Owned>,
}

fn inspect_pending(
    store: &Store,
    trial: &dyn Target,
    record: &Record,
    committed: bool,
) -> Result<Vec<Physical>> {
    let mut inspector = Inspector::default();
    let journal = pending(record)?;
    let active = record.active.as_ref();
    if !trial.track_unrelated_entries() {
        let names = journal
            .retention
            .keys()
            .map(String::as_str)
            .chain(journal.changes.iter().map(|change| change.name.as_str()))
            .collect();
        backend::foreigners(trial, &names, &names)?;
    }
    ensure!(
        committed || journal.predecessor.as_deref() == active.map(|receipt| receipt.id.as_str()),
        "CORRUPT_RECEIPT 当前隔离回执与日志前驱不一致"
    );
    let mut facts = Vec::new();
    let mut staged_names = BTreeSet::new();
    let mut undo_names = BTreeSet::new();
    for name in journal.retention.keys() {
        let item = active
            .and_then(|receipt| receipt.files.get(name))
            .context("CORRUPT_RECEIPT 保留文件未记录归属")?;
        inspector.object(store, &item.wanted)?;
        inspector.owned(&owned_path(&trial.data(), name)?, item)?;
    }
    for change in &journal.changes {
        let target = owned_path(&trial.data(), &change.name)?;
        let stage = owned_path(&trial.stage(), &change.name)?;
        let undo = owned_path(&trial.undo(), &change.name)?;
        if let Some(old) = &change.old {
            inspector.object(store, &old.wanted)?;
        }
        if let Some(wanted) = &change.wanted {
            inspector.object(store, wanted)?;
        }
        let mut found = Physical::default();
        if backend::is_present(&stage)? {
            let from_intent = change
                .wanted
                .as_ref()
                .filter(|item| change.stage_intent && item.mode == Mode::Link)
                .map(|item| Owned {
                    wanted: item.clone(),
                    identity: item.source,
                });
            let stage_owner = if let Some(owned) = change.staged.as_ref().or(from_intent.as_ref()) {
                owned.clone()
            } else if let Some(wanted) = change
                .wanted
                .as_ref()
                .filter(|item| change.stage_intent && item.mode == Mode::Copy)
                && let Some(identity) = change.copy_identity
            {
                backend::verified_copy_prefix(store, &stage, wanted, identity)?
            } else {
                anyhow::bail!("NEEDS_ATTENTION 未能归属暂存文件，已保留");
            };
            inspector.owned(&stage, &stage_owner)?;
            staged_names.insert(change.name.as_str());
            found.stage = Some(stage_owner);
        }
        if backend::is_present(&undo)? {
            let old = change
                .old
                .as_ref()
                .filter(|_| change.old_intent)
                .context("NEEDS_ATTENTION 撤回目录出现无法归属的内容")?;
            inspector.owned(&undo, old)?;
            undo_names.insert(change.name.as_str());
            found.undo = Some(old.clone());
        }
        if backend::is_present(&target)? {
            let identity = backend::file_key(&target)?;
            if let Some(new) = change
                .staged
                .as_ref()
                .filter(|item| change.new_intent && item.identity == identity)
            {
                inspector.owned(&target, new)?;
                found.target_new = Some(new.clone());
            } else if let Some(old) = change
                .old
                .as_ref()
                .filter(|item| !committed && item.identity == identity)
            {
                inspector.owned(&target, old)?;
                found.target_old = Some(old.clone());
            } else {
                anyhow::bail!("NEEDS_ATTENTION 目标出现无法归属的文件，保持现场");
            }
        }
        if !committed {
            ensure!(
                usize::from(found.target_old.is_some()) + usize::from(found.undo.is_some())
                    == usize::from(change.old.is_some()),
                "NEEDS_ATTENTION 原文件同名别名缺失或重叠"
            );
        } else {
            ensure!(
                active.and_then(|r| r.files.get(&change.name)) == found.target_new.as_ref(),
                "DRIFT_CHANGED 已提交的隔离数据发生变化，保留成功回执"
            );
        }
        ensure!(
            !(found.target_new.is_some() && found.stage.is_some()),
            "NEEDS_ATTENTION 新文件同时出现在多个阶段"
        );
        facts.push(found);
    }
    known_work_files(&trial.stage(), &staged_names)?;
    known_work_files(&trial.undo(), &undo_names)?;
    inspector.finish()?;
    Ok(facts)
}

fn known_work_files(path: &Path, known: &BTreeSet<&str>) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let name = entry?.file_name();
        ensure!(
            name.to_str().is_some_and(|name| known.contains(name)),
            "NEEDS_ATTENTION 隔离工作目录含未知文件，保持现场"
        );
    }
    Ok(())
}

pub(super) fn recover(store: &Store, trial: &dyn Target, run: Hook<'_>) -> Result<Recovery> {
    let mut record = trial.load(store)?;
    let _lock = trial.lock(&record)?;
    recover_locked(store, trial, &mut record, run)
}

fn recover_locked(
    store: &Store,
    trial: &dyn Target,
    record: &mut Record,
    run: Hook<'_>,
) -> Result<Recovery> {
    let Some(log) = &record.pending else {
        return Ok(Recovery::Idle);
    };
    let committed = record
        .active
        .as_ref()
        .is_some_and(|receipt| receipt.id == log.operation);
    let physical = inspect_pending(store, trial, record, committed)?;
    if !committed {
        record
            .pending
            .as_mut()
            .context("CORRUPT_RECEIPT 缺少撤回日志")?
            .rolling_back = true;
        trial.save(store, record)?;
        let log = pending(record)?;
        let mut indices = (0..log.changes.len()).collect::<Vec<_>>();
        indices.sort_by(|&a, &b| {
            order(&log.changes[a].name, true).cmp(&order(&log.changes[b].name, true))
        });
        // Remove new main files before new companions; restore old companions first.
        for &index in indices.iter().rev() {
            let change = &log.changes[index];
            if let Some(new) = &physical[index].target_new {
                run(Point::Rollback)?;
                trial.verify(store, record)?;
                backend::move_owned(
                    &owned_path(&trial.data(), &change.name)?,
                    &owned_path(&trial.stage(), &change.name)?,
                    new,
                    true,
                )?;
            }
        }
        for index in indices {
            let change = &log.changes[index];
            if let Some(old) = &physical[index].undo {
                run(Point::Rollback)?;
                trial.verify(store, record)?;
                backend::move_owned(
                    &owned_path(&trial.undo(), &change.name)?,
                    &owned_path(&trial.data(), &change.name)?,
                    old,
                    false,
                )?;
            }
        }
    }
    let physical = inspect_pending(store, trial, record, committed)?;
    let log = pending(record)?;
    for (change, paths) in log.changes.iter().zip(physical) {
        if let Some(item) = paths.stage {
            run(Point::Cleanup)?;
            trial.verify(store, record)?;
            backend::remove_owned(&owned_path(&trial.stage(), &change.name)?, &item)?;
        }
        if let Some(item) = paths.undo {
            ensure!(committed, "NEEDS_ATTENTION 旧文件未能还原");
            run(Point::Cleanup)?;
            trial.verify(store, record)?;
            backend::remove_owned(&owned_path(&trial.undo(), &change.name)?, &item)?;
        }
    }
    backend::require_empty(&trial.stage())?;
    backend::require_empty(&trial.undo())?;
    record.pending = None;
    trial.save(store, record)?;
    Ok(if committed {
        Recovery::Committed
    } else {
        Recovery::RolledBack
    })
}
