use super::*;

pub(crate) struct AdoptionProjection {
    pub plan: crate::plan::Plan,
    pub source: String,
    pub loader: Option<String>,
}

pub(crate) fn adoption_projection(
    store: &mut Store,
    migration: &Migration,
    profile_id: &str,
) -> Result<AdoptionProjection> {
    migration.verify(store)?;
    let installed = store.state.target(profile_id)?;
    let (receipt_id, old_key) = installed
        .migration
        .as_deref()
        .and_then(|value| value.split_once('/'))
        .map(|(receipt, key)| (receipt.to_owned(), key.to_owned()))
        .context("ARSENAL_HANDOFF 请选择这份 Arsenal 来源已迁入的预设")?;
    let deployed = migration
        .deployed
        .as_deref()
        .context("ARSENAL_HANDOFF 来源没有上次部署记录")?;
    ensure!(
        deployed == old_key,
        "ARSENAL_HANDOFF 所选迁入预设与来源的上次部署不同"
    );
    let raw: String = store
        .conn
        .query_row(
            "SELECT receipt FROM migrations WHERE id=?1",
            [&receipt_id],
            |row| row.get(0),
        )
        .context("ARSENAL_HANDOFF 找不到这套预设的迁入回执")?;
    let receipt = parse_receipt(&raw)?;
    let history = receipt
        .profiles
        .iter()
        .find(|profile| profile.profile_id == profile_id && profile.key == deployed)
        .context("ARSENAL_HANDOFF 找不到来源上次部署对应的迁入记录")?;
    let prepared = prepared(migration)?;
    let source = prepared
        .profiles
        .iter()
        .find(|profile| profile.key == deployed)
        .context("ARSENAL_HANDOFF 请先只读核对来源上次部署的预设")?;
    ensure!(
        source.rows.len() == history.rows.len(),
        "ARSENAL_HANDOFF 来源成员名单已不同，请重新迁入后核对"
    );
    let mut frozen = store.state.clone();
    let mut profile = installed.clone();
    profile.name.clone_from(&source.name);
    profile.members.clear();
    profile.migration = None;
    profile.reviewed = None;
    frozen.loader = None;
    let mut observed = BTreeSet::new();
    let mut linked = BTreeSet::new();
    for (rank, (row, before)) in source.rows.iter().zip(&history.rows).enumerate() {
        let enabled = row
            .enabled
            .with_context(|| format!("ARSENAL_HANDOFF 无法确认「{}」当时的启用状态", row.name))?;
        let index = row
            .scan
            .with_context(|| format!("ARSENAL_HANDOFF 「{}」的来源文件不完整", row.name))?;
        let scan = &prepared.sources[index];
        let mid = before
            .mod_id
            .as_deref()
            .with_context(|| format!("ARSENAL_HANDOFF 「{}」没有完整迁入", row.name))?;
        ensure!(
            row.issue.is_none()
                && !row.skipped_mapping
                && before.status != "skipped"
                && row.key == before.key
                && row.source_id == before.source_id
                && row.source_rank == before.source_rank
                && rank == before.rank
                && Some(enabled) == before.source_enabled
                && Some(enabled) == before.enabled
                && before.source_build.as_ref() == Some(&scan.scan.fingerprint)
                && row.options == before.options
                && row.source_options == before.source_options,
            "ARSENAL_HANDOFF 「{}」的文件、顺序或选择与迁入时不同，请重新核对来源",
            row.name
        );
        ensure!(
            linked.insert(mid),
            "ARSENAL_HANDOFF 来源有多行指向「{}」，无法确定唯一部署",
            row.name
        );
        let registered = store.state.work(mid)?;
        ensure!(
            registered.loader == scan.loader && (before.placement == "loader") == scan.loader,
            "ARSENAL_HANDOFF 「{}」的加载器归属不同",
            row.name
        );
        let mut builds = registered.builds.iter();
        let mut matched = None;
        for build in &mut builds {
            if store.catalog(build)?.1 == scan.scan.fingerprint {
                ensure!(
                    matched.is_none(),
                    "ARSENAL_HANDOFF 「{}」的来源版本不能唯一确认",
                    row.name
                );
                matched = Some(build.clone());
            }
        }
        let build = matched
            .with_context(|| format!("ARSENAL_HANDOFF 资料库缺少「{}」的来源版本", row.name))?;
        if enabled && scan.loader {
            ensure!(
                frozen.loader.is_none() && model::known_loader(store.get(&build)?.as_ref()),
                "ARSENAL_HANDOFF 无法确认唯一且已知的来源主加载器"
            );
            frozen.loader = Some(mid.to_owned());
        }
        if !scan.loader {
            profile.members.push(Member {
                mod_id: mid.to_owned(),
                enabled,
                section: row.section.clone(),
            });
        }
        frozen.work_mut(mid)?.selected = Selection {
            build_id: build,
            options: row.options.clone(),
        };
        observed.insert(index);
    }
    verify_sources(store, migration, prepared, &observed)?;
    let origin = model::digest(&(
        "arsenal-handoff-v1",
        receipt_id,
        &migration.source.hash,
        deployed,
        &history.rows,
    ))?;
    frozen.active = profile_id.to_owned();
    *frozen.current_mut()? = profile;
    let loader = frozen.loader.clone();
    let plan = crate::plan::compute_snapshot(store, frozen)?;
    ensure!(
        !plan.blocked(),
        "ARSENAL_HANDOFF 无法完整重建来源预设的补丁计划"
    );
    Ok(AdoptionProjection {
        plan,
        source: origin,
        loader,
    })
}
