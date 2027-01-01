use super::*;

pub(crate) fn run(store: &Store, key: &str, intent: &str) -> Result<Value> {
    release(store, key, intent, &mut process::require_closed)
}

pub(super) fn begin_handoff(
    store: &Store,
    target: &Game,
    record: &mut Record,
    key: &str,
    intent: &str,
) -> Result<()> {
    ensure!(
        record.origin.is_some() && record.pending.is_none() && record.releasing.is_none(),
        "ARSENAL_HANDOFF 交还前请先核对当前部署"
    );
    let layout = record
        .layout
        .as_ref()
        .context("CORRUPT_RECEIPT 缺少已核对的部署工作目录")?;
    let tomb = target
        .root()
        .join(format!(".divecrate-release-{}", target.id));
    ensure!(
        !backend::is_present(&tomb)?,
        "FOREIGN_TARGET 找到无法归属的解除关联目录"
    );
    verify_control(target, store, &target.work(), layout, false)?;
    record.handoff_pending = true;
    record.handoff_request = Some(DeploymentRequest {
        key: key.into(),
        intent: intent.into(),
        revision: store.state.rev,
    });
    record.releasing = Some(ReleaseStatus::Planned);
    persist(store, target, record)
}

pub(super) fn release(
    store: &Store,
    key: &str,
    intent: &str,
    guard: &mut dyn FnMut() -> Result<()>,
) -> Result<Value> {
    let selected = stored(store)?.context("NEED_GAME_TARGET 当前没有关联的游戏目录")?;
    let target = Game::from_selected(store, &selected)?;
    let mut record = selected.record;
    target.verify_installation(store, &record)?;
    ensure!(
        record.pending.is_none()
            && (record.handoff_pending && record.releasing.is_some()
                || record.origin.is_none()
                    && record
                        .active
                        .as_ref()
                        .is_none_or(|receipt| receipt.files.is_empty())),
        "IN_USE 请先核对中断的操作并清除当前部署"
    );
    let control = target.work();
    if record.layout.is_none() && record.releasing.is_none() && !backend::is_present(&control)? {
        return forget(store, &target, key, intent, None);
    }

    let tomb = target
        .root()
        .join(format!(".divecrate-release-{}", target.id));
    guard()?;
    if record.handoff_pending {
        adoption::verify_handoff_files(store, &target, &record, guard)?;
    }
    if record.releasing.is_none() {
        ensure!(
            !backend::is_present(&tomb)?,
            "FOREIGN_TARGET 找到无法归属的解除关联目录"
        );
        if record.layout.is_none() {
            record.layout = Some(target.inspect_layout(store)?);
        }
        let layout = record.layout.as_ref().unwrap();
        let _lock = target.lock(&record)?;
        verify_control(&target, store, &control, layout, false)?;
        record.releasing = Some(ReleaseStatus::Planned);
        persist(store, &target, &record)?;
    }
    let layout = record
        .layout
        .as_ref()
        .context("CORRUPT_RECEIPT 找不到解除关联的所有权记录")?
        .clone();

    if record.releasing == Some(ReleaseStatus::Planned) {
        if !backend::is_present(&tomb)? {
            let lock = target.lock(&record)?;
            verify_control(&target, store, &control, &layout, false)?;
            // The library holds its exclusive writer lock independently. Close
            // the target file handle so Windows can rename its parent directory.
            drop(lock);
            guard()?;
            target.verify_installation(store, &record)?;
            verify_control(&target, store, &control, &layout, false)?;
            ensure!(
                backend::dir_key(&control)? == layout.anchor,
                "TARGET_CHANGED 改名前解除关联目录已被替换"
            );
            fsx::publish_new(&control, &tomb)?;
            let moved = backend::dir_key(&tomb)
                .context("NEEDS_ATTENTION 无法核实移出目录的身份，已保留")?;
            if let Err(error) = verify_control(&target, store, &tomb, &layout, false) {
                guard().context("NEEDS_ATTENTION 已保留移出目录，需关闭游戏后核对")?;
                target.verify_installation(store, &record)?;
                if return_to_vacant_origin(&target, &record, &control, &tomb, moved)? {
                    return Err(
                        error.context("TARGET_CHANGED 解除关联时目录发生变化，已无覆盖退回原位")
                    );
                }
                return Err(error.context("NEEDS_ATTENTION 无法安全退回移出的目录，已保留"));
            }
            backend::sync_dir(target.root())?;
        } else {
            verify_control(&target, store, &tomb, &layout, false)?;
        }
        record.releasing = Some(ReleaseStatus::Cleaning);
        persist(store, &target, &record)?;
    }
    if backend::is_present(&tomb)? {
        verify_control(&target, store, &tomb, &layout, true)?;
        for (name, identity) in [("stage", layout.stage), ("undo", layout.undo)] {
            let path = tomb.join(name);
            if backend::is_present(&path)? {
                guard()?;
                target.verify_installation(store, &record)?;
                ensure!(
                    backend::dir_key(&tomb)? == layout.anchor
                        && backend::dir_key(&path)? == identity,
                    "TARGET_CHANGED 暂存目录身份发生变化"
                );
                backend::require_empty(&path)?;
                fs::remove_dir(path)?;
            }
        }
        let marker = target.marker_text(store);
        for (name, identity, bytes) in [
            ("owner", layout.marker, marker.as_bytes()),
            ("target.lock", layout.lock, &[][..]),
        ] {
            let path = tomb.join(name);
            if backend::is_present(&path)? {
                guard()?;
                target.verify_installation(store, &record)?;
                ensure!(
                    backend::dir_key(&tomb)? == layout.anchor,
                    "TARGET_CHANGED 解除关联目录身份发生变化"
                );
                backend::remove_control_file(&path, identity, bytes)?;
            }
        }
        guard()?;
        target.verify_installation(store, &record)?;
        ensure!(
            backend::dir_key(&tomb)? == layout.anchor,
            "TARGET_CHANGED 解除关联目录身份发生变化"
        );
        backend::require_empty(&tomb)?;
        fs::remove_dir(&tomb)?;
        backend::sync_dir(target.root())?;
    }
    if record.handoff_pending {
        guard()?;
        adoption::verify_handoff_files(store, &target, &record, guard)?;
    }
    forget(store, &target, key, intent, record.handoff_request.as_ref())
}

fn return_to_vacant_origin(
    target: &Game,
    record: &Record,
    original: &Path,
    moved: &Path,
    observed: Key,
) -> Result<bool> {
    if original.parent() != Some(target.root())
        || moved.parent() != Some(target.root())
        || backend::dir_key(target.root())? != record.game_root
        || backend::is_present(original)?
        || backend::dir_key(moved)? != observed
    {
        return Ok(false);
    }
    fsx::publish_new(moved, original)
        .context("NEEDS_ATTENTION 原位置发生变化，已保留移出的目录")?;
    ensure!(
        backend::dir_key(original)? == observed,
        "NEEDS_ATTENTION 移回期间目录身份发生变化"
    );
    backend::sync_dir(target.root())?;
    Ok(true)
}

fn verify_control(
    target: &Game,
    store: &Store,
    work: &Path,
    layout: &Layout,
    allow_missing: bool,
) -> Result<()> {
    let work =
        fsx::local_existing(work, true).context("TARGET_CHANGED 解除关联的工作目录不可访问")?;
    ensure!(
        backend::dir_key(&work)? == layout.anchor,
        "TARGET_CHANGED 解除关联目录身份发生变化"
    );
    for entry in fs::read_dir(&work)? {
        let name = entry?.file_name();
        ensure!(
            matches!(
                name.to_str(),
                Some("owner" | "target.lock" | "stage" | "undo")
            ),
            "FOREIGN_TARGET 部署工作目录包含陌生条目 {:?}，已保留",
            name
        );
    }
    for (name, identity) in [("stage", layout.stage), ("undo", layout.undo)] {
        let path = work.join(name);
        if backend::is_present(&path)? {
            ensure!(
                backend::dir_key(&path)? == identity,
                "TARGET_CHANGED 暂存目录身份发生变化"
            );
            backend::require_empty(&path)?;
        } else {
            ensure!(allow_missing, "TARGET_CHANGED 缺少原有的暂存目录");
        }
    }
    let marker = target.marker_text(store);
    for (name, identity, contents) in [
        ("owner", layout.marker, marker.as_bytes()),
        ("target.lock", layout.lock, &[][..]),
    ] {
        let path = work.join(name);
        if backend::is_present(&path)? {
            let file = fsx::plain(&path, true)?;
            ensure!(
                Key::from(fsx::file_id(&file)?) == identity,
                "TARGET_CHANGED 部署标记或锁身份发生变化"
            );
            ensure!(
                file.metadata()?.len() == contents.len() as u64,
                "TARGET_CHANGED 部署标记或锁长度发生变化"
            );
            // Windows forbids reading a locked range through a second handle.
            // The zero-length lock has no content beyond its checked length.
            if contents.is_empty() {
                continue;
            }
            let mut bytes = Vec::new();
            file.take(contents.len() as u64 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(bytes == contents, "TARGET_CHANGED 部署标记或锁内容发生变化");
        } else {
            ensure!(allow_missing, "TARGET_CHANGED 缺少原有的部署标记或锁");
        }
    }
    Ok(())
}

fn persist(store: &Store, game: &Game, record: &Record) -> Result<()> {
    store.check()?;
    ensure!(
        store.conn.execute(
            "UPDATE game_deploy_target SET record=?1 WHERE selected=1 AND id=?2 AND root=?3",
            params![
                serde_json::to_string(record)?,
                game.id,
                game.root().to_str()
            ],
        )? == 1,
        "TARGET_CHANGED 无法记住解除关联的进度"
    );
    Ok(())
}

fn forget(
    store: &Store,
    game: &Game,
    key: &str,
    intent: &str,
    handoff: Option<&DeploymentRequest>,
) -> Result<Value> {
    store.check()?;
    let tx = store.conn.unchecked_transaction()?;
    ensure!(
        tx.execute(
            "DELETE FROM game_deploy_target WHERE selected=1 AND id=?1 AND root=?2",
            params![game.id, game.root().to_str()],
        )? == 1,
        "TARGET_CHANGED 无法解除已选安装的关联"
    );
    let result = json!({"released":true,"location":fsx::display(game.root())});
    if let Some(original) = handoff {
        remember_request(
            &tx,
            original.revision,
            &original.key,
            &original.intent,
            &result,
        )?;
    }
    if handoff.is_none_or(|original| original.key != key) {
        remember_request(&tx, store.state.rev, key, intent, &result)?;
    }
    tx.commit()?;
    Ok(result)
}
