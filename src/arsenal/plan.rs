use super::{
    Answer, Decision, FrozenScan, Migration, ModRoot, Prepared, PreparedRow, scan_source,
    validate_answers,
};
use crate::model::{self, ArsenalRecord, ArsenalSource, Member, Options, Profile, Selection};
use crate::store::{Save, Store, insert_scan};
use anyhow::{Context, Result, ensure};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod adoption;
pub(crate) use adoption::{AdoptionProjection, adoption_projection};

const SCHEMA: u32 = 1;

struct Decisions<'a> {
    rows: Vec<Decision>,
    duplicates: Vec<(String, Vec<&'a PreparedRow>)>,
    shared: Vec<(String, Vec<&'a PreparedRow>)>,
}

type SharedValues<'a> = BTreeMap<(String, String), Vec<&'a PreparedRow>>;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    schema: u32,
    initial_choices: BTreeMap<String, Selection>,
    selection_digest: String,
    global_loader: Option<String>,
    profiles: Vec<ReceiptProfile>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReceiptProfile {
    key: String,
    name: String,
    profile_id: String,
    global_diff: String,
    rows: Vec<ReceiptRow>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReceiptRow {
    key: String,
    name: String,
    source_id: Option<String>,
    source_rank: usize,
    rank: usize,
    source_enabled: Option<bool>,
    enabled: Option<bool>,
    source_build: Option<String>,
    source_version: Option<String>,
    source_options: Value,
    #[serde(default, skip_serializing_if = "ArsenalSource::is_empty")]
    source_metadata: ArsenalSource,
    options: Options,
    choice_summary: String,
    section: String,
    placement: String,
    status: String,
    diff: String,
    mod_id: Option<String>,
}

fn prepared(migration: &Migration) -> Result<&Prepared> {
    migration
        .prepared
        .as_ref()
        .context("ARSENAL_MAPPING 先确认来源映射")
}

fn scan_for<'a>(prepared: &'a Prepared, row: &PreparedRow) -> Option<&'a FrozenScan> {
    row.scan.and_then(|index| prepared.sources.get(index))
}

fn skip_key(row: &PreparedRow) -> String {
    format!("skip:{}", row.key)
}

fn enabled_key(row: &PreparedRow) -> String {
    format!("enabled:{}", row.key)
}

fn collect(prepared: &Prepared) -> Result<Decisions<'_>> {
    let mut rows = Vec::new();
    let mut duplicates = Vec::new();
    let mut shared = BTreeMap::<&str, SharedValues<'_>>::new();
    let mut locations = BTreeMap::new();
    for profile in &prepared.profiles {
        let mut grouped = BTreeMap::<&str, Vec<&PreparedRow>>::new();
        for row in &profile.rows {
            locations.insert(row.key.as_str(), profile.name.as_str());
            if row.issue.is_some() && !row.skipped_mapping {
                rows.push(Decision {
                    key: skip_key(row),
                    name: format!(
                        "{} / 第 {} 行：{}。",
                        profile.name,
                        row.source_rank + 1,
                        row.name
                    ),
                    choices: vec![Answer::new("skip", "保留缺口并跳过此行")],
                });
            }
            if let (Some(group), Some(source)) = (row.group.as_deref(), scan_for(prepared, row)) {
                if row.enabled.is_none() {
                    rows.push(Decision {
                        key: enabled_key(row),
                        name: format!(
                            "{} / 第 {} 行：原启用状态不明确",
                            profile.name,
                            row.source_rank + 1
                        ),
                        choices: vec![Answer::new("on", "启用"), Answer::new("off", "禁用")],
                    });
                }
                grouped.entry(group).or_default().push(row);
                if source.matched.is_none() {
                    shared
                        .entry(group)
                        .or_default()
                        .entry((
                            source.scan.fingerprint.clone(),
                            model::digest(&row.options)?,
                        ))
                        .or_default()
                        .push(row);
                }
            }
        }
        for candidates in grouped.into_values().filter(|items| items.len() > 1) {
            let stable_key = candidates.iter().map(|row| &row.key).collect::<Vec<_>>();
            let key = format!("duplicate:{}", model::digest(&stable_key)?);
            rows.push(Decision {
                key: key.clone(),
                name: format!(
                    "{} 中重复引用 {}，请选择保留的源行",
                    profile.name, candidates[0].name
                ),
                choices: candidates
                    .iter()
                    .map(|row| {
                        Answer::new(
                            row.key.clone(),
                            format!("源第 {} 行 · {}", row.source_rank + 1, row.summary),
                        )
                    })
                    .collect(),
            });
            duplicates.push((key, candidates));
        }
    }
    let mut shared_decisions = Vec::new();
    for (group, candidates) in shared {
        if candidates.len() <= 1 {
            continue;
        }
        // Different values require a decision. Keep all sources for each value
        // because the player may explicitly drop one of the equivalent rows.
        let candidates = candidates.into_values().flatten().collect::<Vec<_>>();
        let key = format!("shared:{}", model::digest(&group)?);
        rows.push(Decision {
            key: key.clone(),
            name: format!("请选择 {} 的跨预设共用版本和可选内容", candidates[0].name),
            choices: candidates
                .iter()
                .map(|row| {
                    let profile = locations.get(row.key.as_str()).copied().unwrap_or("");
                    Answer::new(
                        row.key.clone(),
                        format!(
                            "{profile} · 源第 {} 行 · {} · {}",
                            row.source_rank + 1,
                            row.name,
                            row.summary
                        ),
                    )
                })
                .collect(),
        });
        shared_decisions.push((key, candidates));
    }
    Ok(Decisions {
        rows,
        duplicates,
        shared: shared_decisions,
    })
}

fn fingerprint(
    migration: &Migration,
    prepared: &Prepared,
    resolutions: &BTreeMap<String, String>,
) -> Result<String> {
    let rows = prepared
        .profiles
        .iter()
        .flat_map(|profile| {
            profile.rows.iter().map(|row| {
                let source =
                    scan_for(prepared, row).map(|scan| (&scan.relative, &scan.scan.fingerprint));
                (&profile.key, &row.key, source, &row.options)
            })
        })
        .collect::<Vec<_>>();
    let remapping = resolutions
        .iter()
        .filter(|(key, _)| !key.starts_with("shared:"))
        .collect::<Vec<_>>();
    let base = model::digest(&(
        SCHEMA,
        &migration.source.hash,
        migration.top,
        &migration.mappings,
        rows,
        remapping,
    ))?;
    if let Some(keys) = &migration.subset {
        model::digest(&("arsenal-profile-subset-v1", base, keys))
    } else {
        // The 0.1.0 fingerprint must still match receipts for the full selection.
        Ok(base)
    }
}

fn historical(store: &Store, fingerprint: &str) -> Result<Option<(String, Receipt)>> {
    let result: Option<(String, String)> = store
        .conn
        .query_row(
            "SELECT id,receipt FROM migrations WHERE fingerprint=?1",
            [fingerprint],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    result
        .map(|(id, raw)| Ok((id, parse_receipt(&raw)?)))
        .transpose()
}

fn parse_receipt(raw: &str) -> Result<Receipt> {
    let receipt: Receipt = serde_json::from_str(raw).context("ARSENAL_RECEIPT 迁移回执无法读取")?;
    ensure!(
        receipt.schema == SCHEMA
            && model::digest(&receipt.initial_choices)? == receipt.selection_digest,
        "ARSENAL_RECEIPT 迁移回执或冻结选择不完整"
    );
    Ok(receipt)
}

fn pre_diff(store: &Store, prepared: &Prepared, row: &PreparedRow) -> Result<String> {
    if let Some(issue) = &row.issue {
        return Ok(issue.clone());
    }
    let Some(source) = scan_for(prepared, row) else {
        return Ok(String::new());
    };
    if source.loader {
        return Ok("来源主加载器只入库，沿用当前全局加载器。".to_owned());
    }
    if let Some(id) = &source.matched {
        let work = store.state.work(id)?;
        let same = store.catalog(&work.selected.build_id)?.1 == source.scan.fingerprint
            && work.selected.options == row.options;
        if !same {
            return Ok("此来源使用的版本或可选内容与当前共用选择不同。".to_owned());
        }
    }
    Ok(String::new())
}

pub(super) fn view(store: &Store, migration: &Migration) -> Result<Value> {
    let prepared = prepared(migration)?;
    let mut decisions = collect(prepared)?.rows;
    let can_replay = decisions
        .iter()
        .all(|decision| decision.key.starts_with("shared:"));
    let replay = if can_replay {
        historical(store, &fingerprint(migration, prepared, &BTreeMap::new())?)?
    } else {
        None
    };
    if let Some((id, receipt)) = replay {
        decisions.clear();
        return Ok(
            json!({"profiles":receipt.profiles,"decisions":decisions,"warnings":["来源快照已迁移，保留现有预设和共用选择。"],"needsMapping":false,
            "selectedSourceProfile":migration.selected,"deployedSourceProfile":migration.deployed,"unusedLibraryItems":migration.unused,"replay":true,"receiptId":id}),
        );
    }
    let mut profiles = Vec::new();
    for profile in &prepared.profiles {
        let mut rows = Vec::new();
        for (rank, row) in profile.rows.iter().enumerate() {
            let scan = scan_for(prepared, row);
            let status = if row.skipped_mapping {
                "skipped"
            } else if row.issue.is_some() {
                "missing"
            } else if row.enabled.is_none() {
                "needsDecision"
            } else if scan.is_some_and(|scan| scan.matched.is_some()) {
                "reuse"
            } else {
                "copy"
            };
            rows.push(json!({"name":row.name,"key":row.key,"enabled":row.enabled,"rank":rank,
                "sourceRank":row.source_rank,"choiceSummary":row.summary,"diff":pre_diff(store, prepared, row)?,"sourceMetadata":row.source_metadata,
                "section":row.section,"placement":if scan.is_some_and(|scan| scan.loader) {"loader"} else {"member"},"status":status}));
        }
        profiles.push(json!({"key":profile.key,"name":profile.name,"rows":rows}));
    }
    let warnings = vec!["源部署状态、分隔线颜色、折叠与空分组只作来源说明。"];
    Ok(
        json!({"profiles":profiles,"decisions":decisions,"warnings":warnings,
        "selectedSourceProfile":migration.selected,"deployedSourceProfile":migration.deployed,"unusedLibraryItems":migration.unused,"needsMapping":false,"replay":false}),
    )
}

pub fn commit(
    store: &mut Store,
    migration: Migration,
    resolutions: BTreeMap<String, String>,
    key: &str,
    intent: &str,
) -> Result<Value> {
    if let Some(previous) = store.replay(key, intent)? {
        return Ok(previous);
    }
    migration.verify(store)?;
    let prepared = prepared(&migration)?;
    let mapping = fingerprint(&migration, prepared, &resolutions)?;
    if let Some((id, receipt)) = historical(store, &mapping)? {
        verify_sources(store, &migration, prepared, &receipt_sources(prepared))?;
        return store.save(Save {
            key,
            intent,
            state: store.state.clone(),
            builds: Vec::new(),
            migration: None,
            remove_builds: Vec::new(),
            result: json!({"profiles":receipt.profiles.len(),"receiptId":id,"replay":true}),
        });
    }
    let decisions = collect(prepared)?;
    validate_answers(&decisions.rows, &resolutions)?;
    let skipped = skipped_rows(&decisions, &resolutions);
    let mut used = BTreeSet::new();
    for row in prepared.profiles.iter().flat_map(|profile| &profile.rows) {
        if let Some(index) = row.scan.filter(|_| !skipped.contains(row.key.as_str())) {
            used.insert(index);
        }
    }
    let mut picked = BTreeMap::<&str, &PreparedRow>::new();
    for (decision, rows) in &decisions.shared {
        let item = rows
            .iter()
            .copied()
            .find(|row| row.key == resolutions[decision])
            .context("ARSENAL_DECISIONS 选择的共用结果缺少有效来源行")?;
        ensure!(
            !skipped.contains(item.key.as_str()),
            "ARSENAL_DECISIONS 共用选择引用了已跳过的源行，请选择保留的来源行"
        );
        picked.insert(
            item.group
                .as_deref()
                .context("ARSENAL_OPTION 共用选项缺少对应作品")?,
            item,
        );
    }
    verify_sources(store, &migration, prepared, &used)?;
    let mut state = store.state.clone();
    let mut builds = Vec::new();
    let mut associated = BTreeMap::new();
    let mut rows = BTreeMap::new();
    for row in prepared
        .profiles
        .iter()
        .flat_map(|profile| &profile.rows)
        .filter(|row| !skipped.contains(row.key.as_str()))
    {
        if let Some(scan) = row.scan {
            rows.entry(scan).or_insert(row);
        }
    }
    for &index in &used {
        let scanned = &prepared.sources[index];
        let row = rows
            .get(&index)
            .context("ARSENAL_RECEIPT 来源选择没有对应行")?;
        let (mid, bid, added) = insert_scan(
            &mut state,
            store,
            &mut builds,
            &scanned.scan,
            &row.options,
            false,
        )?;
        associated.insert(index, (mid, bid, added));
    }
    for row in picked.values() {
        let index = row.scan.context("ARSENAL_OPTION 共用选项缺少成品")?;
        let (mid, bid, _) = &associated[&index];
        if prepared.sources[index].matched.is_none() {
            state.work_mut(mid)?.selected = Selection {
                build_id: bid.clone(),
                options: row.options.clone(),
            };
        }
    }
    let mut initial_choices = BTreeMap::new();
    for (mid, _, _) in associated.values() {
        initial_choices.insert(mid.clone(), state.work(mid)?.selected.clone());
    }
    if let Some(mid) = &state.loader {
        initial_choices.insert(mid.clone(), state.work(mid)?.selected.clone());
    }
    let receipt_id = model::id();
    let mut profiles = Vec::new();
    for draft in &prepared.profiles {
        let mut profile = Profile::new(&unique_name(&state, &draft.name)?);
        profile.migration = Some(format!("{receipt_id}/{}", draft.key));
        let mut history = Vec::new();
        for (rank, row) in draft.rows.iter().enumerate() {
            let enabled = row.enabled.or_else(|| {
                resolutions
                    .get(&enabled_key(row))
                    .map(|choice| choice == "on")
            });
            let source = scan_for(prepared, row);
            let accepted = row
                .scan
                .and_then(|index| associated.get(&index))
                .filter(|_| !skipped.contains(row.key.as_str()));
            let (mod_id, placement, status, diff) = if let Some((mid, bid, added)) = accepted {
                let work = state.work(mid)?;
                let loader = work.loader;
                let enabled = enabled.context("ARSENAL_DECISIONS 未确认源成员开关")?;
                if !loader {
                    profile.members.push(Member {
                        mod_id: mid.clone(),
                        enabled,
                        section: row.section.clone(),
                    });
                }
                let diff = row_diff(
                    loader,
                    enabled,
                    &row.options,
                    bid,
                    &work.selected,
                    state.loader.as_deref() == Some(mid),
                );
                if !row.source_metadata.is_empty() {
                    let record = ArsenalRecord {
                        build_id: bid.clone(),
                        source: row.source_metadata.clone(),
                    };
                    let sources = &mut state.work_mut(mid)?.arsenal_sources;
                    if !sources.contains(&record) {
                        sources.push(record);
                    }
                }
                (
                    Some(mid.clone()),
                    if loader { "loader" } else { "member" },
                    if *added { "copy" } else { "reuse" },
                    diff,
                )
            } else {
                let reason = row
                    .issue
                    .clone()
                    .unwrap_or_else(|| "已选择保留同一来源作品的另一行。".to_owned());
                (
                    None,
                    if source.is_some_and(|scan| scan.loader) {
                        "loader"
                    } else {
                        "member"
                    },
                    "skipped",
                    reason,
                )
            };
            history.push(ReceiptRow {
                key: row.key.clone(),
                name: row.name.clone(),
                source_id: row.source_id.clone(),
                source_rank: row.source_rank,
                rank,
                source_enabled: row.enabled,
                enabled,
                source_build: source.map(|s| s.scan.fingerprint.clone()),
                source_version: source.map(|s| s.scan.package.name.clone()),
                source_options: row.source_options.clone(),
                source_metadata: row.source_metadata.clone(),
                options: row.options.clone(),
                choice_summary: row.summary.clone(),
                section: row.section.clone(),
                placement: placement.to_owned(),
                status: status.to_owned(),
                diff,
                mod_id,
            });
        }
        let global_diff = global_diff(&history, state.loader.as_deref());
        profiles.push(ReceiptProfile {
            key: draft.key.clone(),
            name: profile.name.clone(),
            profile_id: profile.id.clone(),
            global_diff,
            rows: history,
        });
        state.profiles.push(profile);
    }
    let selection_digest = model::digest(&initial_choices)?;
    let receipt = Receipt {
        schema: SCHEMA,
        initial_choices,
        selection_digest,
        global_loader: state.loader.clone(),
        profiles,
    };
    let sources = used
        .iter()
        .map(|&index| &prepared.sources[index].scan)
        .collect::<Vec<_>>();
    let partial = receipt.profiles.iter().any(|profile| {
        !profile.global_diff.is_empty() || profile.rows.iter().any(|row| !row.diff.is_empty())
    });
    let count = receipt.profiles.len();
    store.materialize(&sources)?;
    migration.verify(store)?;
    store.save(Save {
        key,
        intent,
        state,
        builds,
        migration: Some((receipt_id.clone(), mapping, serde_json::to_value(receipt)?)),
        result: json!({"profiles":count,"receiptId":receipt_id,"replay":false,"partial":partial}),
        remove_builds: Vec::new(),
    })
}

fn skipped_rows<'a>(
    decisions: &'a Decisions<'a>,
    answers: &BTreeMap<String, String>,
) -> BTreeSet<&'a str> {
    decisions
        .duplicates
        .iter()
        .flat_map(|(id, rows)| {
            rows.iter()
                .filter(|row| answers.get(id).is_some_and(|selected| &row.key != selected))
                .map(|row| row.key.as_str())
        })
        .collect()
}

fn receipt_sources(prepared: &Prepared) -> BTreeSet<usize> {
    prepared
        .profiles
        .iter()
        .flat_map(|profile| &profile.rows)
        .filter_map(|row| row.scan)
        .collect()
}

fn verify_sources(
    store: &Store,
    migration: &Migration,
    prepared: &Prepared,
    used: &BTreeSet<usize>,
) -> Result<()> {
    let mods = ModRoot::check(&migration.mods)?;
    for &index in used {
        let old = &prepared.sources[index];
        let new = scan_source(
            store,
            &mods,
            &old.relative,
            old.direct,
            &old.recipe,
            &old.name,
            old.description.as_deref(),
        )
        .context("ARSENAL_SOURCE_CHANGED 来源 MOD 读取或结构发生变化")?;
        ensure!(
            old.id == new.id
                && old.scan.fingerprint == new.scan.fingerprint
                && old.scan.source == new.scan.source,
            "ARSENAL_SOURCE_CHANGED 来源 MOD 在预览后发生变化"
        );
    }
    migration.verify(store)
}

fn unique_name(state: &model::State, name: &str) -> Result<String> {
    if let Ok(name) = state.check_name(name, "") {
        return Ok(name);
    }
    for count in 2..=state.profiles.len().saturating_add(2) {
        let suffix = format!("（Arsenal {count}）");
        let base: String = name
            .chars()
            .take(80usize.saturating_sub(suffix.chars().count()))
            .collect();
        if let Ok(name) = state.check_name(&format!("{base}{suffix}"), "") {
            return Ok(name);
        }
    }
    anyhow::bail!("ARSENAL_PROFILE 无法分配独立的预设名称")
}

fn row_diff(
    loader: bool,
    enabled: bool,
    options: &Options,
    build: &str,
    current: &Selection,
    global: bool,
) -> String {
    if loader {
        if enabled != global {
            return "此预设来源主加载器启用状态与当前全局选择不同。".to_owned();
        }
        if enabled && (build != current.build_id || options != &current.options) {
            return "源加载器版本或可选内容不同，沿用当前全局加载器。".to_owned();
        }
    } else if build != current.build_id || options != &current.options {
        return "来源版本或可选内容与共用选择不同。".to_owned();
    }
    String::new()
}

fn global_diff(rows: &[ReceiptRow], global: Option<&str>) -> String {
    if let Some(global) = global
        && !rows.iter().any(|row| {
            row.placement == "loader"
                && row.enabled == Some(true)
                && row.mod_id.as_deref() == Some(global)
        })
    {
        return "此源预设没有启用当前全局主加载器。".to_owned();
    }
    String::new()
}

pub fn review(store: &Store, profile_id: &str) -> Result<Value> {
    let profile = store.state.target(profile_id)?;
    let Some(reference) = &profile.migration else {
        return Ok(
            json!({"name":profile.name,"rows":[],"needsReview":false,"receiptId":null,"reviewDigest":null}),
        );
    };
    let (receipt_id, source_key) = reference
        .split_once('/')
        .context("ARSENAL_RECEIPT 预设迁移引用不完整")?;
    let raw: String = store
        .conn
        .query_row(
            "SELECT receipt FROM migrations WHERE id=?1",
            [receipt_id],
            |row| row.get(0),
        )
        .context("ARSENAL_RECEIPT 关联的迁移回执不可用")?;
    let receipt = parse_receipt(&raw)?;
    let history = receipt
        .profiles
        .iter()
        .find(|history| history.key == source_key)
        .context("ARSENAL_RECEIPT 找不到此源预设的冻结记录")?;
    let mut rows = Vec::new();
    let mut current = BTreeMap::new();
    let mut differs = false;
    let mut member_index = 0;
    let any_loader =
        store.state.loader.is_some() || history.rows.iter().any(|row| row.placement == "loader");
    if let Some(mid) = &store.state.loader {
        current.insert(mid.clone(), store.state.work(mid)?.selected.clone());
    }
    for row in &history.rows {
        let work = row
            .mod_id
            .as_deref()
            .and_then(|id| store.state.work(id).ok());
        let source_matches = work.is_some_and(|work| {
            row.source_build.as_ref().is_some_and(|expected| {
                store
                    .catalog(&work.selected.build_id)
                    .is_ok_and(|(_, digest)| &digest == expected)
            })
        });
        let diff = if let Some(work) = work {
            current.insert(work.id.clone(), work.selected.clone());
            let source_build = if source_matches {
                work.selected.build_id.as_str()
            } else {
                ""
            };
            row_diff(
                work.loader,
                row.enabled.unwrap_or(false),
                &row.options,
                source_build,
                &work.selected,
                store.state.loader.as_deref() == Some(&work.id),
            )
        } else if row.status == "skipped" {
            row.diff.clone()
        } else {
            "导入的作品已不在资料库。".to_owned()
        };
        let actual_rank = work.and_then(|work| {
            profile
                .members
                .iter()
                .position(|member| member.mod_id == work.id)
        });
        let actual_enabled = actual_rank.map(|i| profile.members[i].enabled);
        let original_member_rank = if row.placement == "member" && row.mod_id.is_some() {
            let rank = member_index;
            member_index += 1;
            Some(rank)
        } else {
            None
        };
        let loader_selection =
            (row.placement == "loader" && row.enabled == Some(true) && source_matches)
                .then(|| row.options.clone());
        let matching_source_choices =
            (row.placement == "member" && source_matches).then_some(&row.options);
        differs |= !diff.is_empty();
        rows.push(json!({"name":row.name,"key":row.key,"enabled":row.enabled,"sourceEnabled":row.source_enabled,
            "rank":row.rank,"sourceRank":row.source_rank,"actualRank":actual_rank,"originalMemberRank":original_member_rank,
            "actualEnabled":actual_enabled,"loaderSelection":loader_selection,"choiceSummary":row.choice_summary,
            "matchingSourceChoices":matching_source_choices,
            "diff":diff,"initialDiff":row.diff,"placement":row.placement,"status":row.status,"section":row.section,
            "sourceOptions":row.source_options,"sourceVersion":row.source_version,"sourceBuild":row.source_build,"modId":row.mod_id,
            "sourceMetadata":row.source_metadata}));
    }
    let global = if any_loader {
        store.state.loader.as_deref()
    } else {
        None
    };
    let global_difference = global_diff(&history.rows, global);
    differs |= !global_difference.is_empty();
    let digest = model::digest(&(receipt_id, source_key, &history.rows, &current, global))?;
    let needs_review = differs && profile.reviewed.as_deref() != Some(digest.as_str());
    Ok(
        json!({"name":profile.name,"rows":rows,"needsReview":needs_review,"receiptId":receipt_id,"reviewDigest":digest,
        "globalLoaderAtImport":receipt.global_loader,"currentGlobalLoader":store.state.loader,"initialChoices":receipt.initial_choices,
        "initialGlobalDiff":history.global_diff,"globalDiff":global_difference,
        "currentSelections":current}),
    )
}

pub fn needs_review(store: &Store, profile_id: &str) -> Result<bool> {
    Ok(review(store, profile_id)?["needsReview"]
        .as_bool()
        .unwrap_or(false))
}

pub fn review_digest(store: &Store, profile_id: &str) -> Result<String> {
    Ok(review(store, profile_id)?["reviewDigest"]
        .as_str()
        .context("ARSENAL_RECEIPT 此预设没有迁移复核")?
        .to_owned())
}
