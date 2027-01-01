//! Read-only Arsenal migration. Only the selected DiveCrate store receives writes.
mod choices;
mod plan;
mod source;

use crate::fsx;
use crate::model::{self, ArsenalSource, Options};
use crate::store::{Scan, Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use source::{Document, LibraryRow, MappedPath, ModRoot, OptionSpec, Snapshot, SourceRow};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(crate) use plan::{AdoptionProjection, adoption_projection};
pub use plan::{commit, needs_review, review, review_digest};

pub struct Migration {
    source: Snapshot,
    mods: PathBuf,
    mods_id: fsx::Identity,
    rev: u64,
    store_id: String,
    top: bool,
    selected: Option<String>,
    deployed: Option<String>,
    subset: Option<Vec<String>>,
    profiles: Vec<DraftProfile>,
    mappings: BTreeMap<String, String>,
    unused: usize,
    prepared: Option<Prepared>,
}

struct DraftProfile {
    key: String,
    name: String,
    rows: Vec<DraftRow>,
}

struct DraftRow {
    key: String,
    source_id: Option<String>,
    name: String,
    description: Option<String>,
    source_rank: usize,
    section: String,
    enabled: Option<bool>,
    path: Result<MappedPath, String>,
    mapping: Option<String>,
    options: [Vec<OptionSpec>; 3],
    source_metadata: ArsenalSource,
}

struct Prepared {
    sources: Vec<FrozenScan>,
    profiles: Vec<PreparedProfile>,
}

struct PreparedProfile {
    key: String,
    name: String,
    rows: Vec<PreparedRow>,
}

struct PreparedRow {
    key: String,
    name: String,
    source_id: Option<String>,
    source_rank: usize,
    section: String,
    enabled: Option<bool>,
    scan: Option<usize>,
    group: Option<String>,
    options: Options,
    summary: String,
    source_options: Value,
    source_metadata: ArsenalSource,
    issue: Option<String>,
    skipped_mapping: bool,
}

struct FrozenScan {
    scan: Scan,
    recipe: Vec<OptionSpec>,
    name: String,
    description: Option<String>,
    relative: String,
    direct: bool,
    id: fsx::Identity,
    matched: Option<String>,
    loader: bool,
    group: String,
}

#[derive(Clone, Serialize)]
struct Decision {
    key: String,
    name: String,
    choices: Vec<Answer>,
}

#[derive(Clone, Serialize)]
struct Answer {
    id: String,
    label: String,
}

impl Answer {
    fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }
}

pub fn preview(
    store: &Store,
    data: &Path,
    mods: &Path,
    top: Option<bool>,
) -> Result<(Migration, Value)> {
    let inventory = load_inventory(store, data)?;
    preview_inventory(store, &inventory, mods, None, top)
}

pub struct Inventory {
    source: Snapshot,
    document: Document,
}

pub fn discover() -> Value {
    let candidate = source::discover_paths()
        .into_iter()
        .find_map(|path| source::local_existing(&path, false));
    json!({"candidate":candidate.as_deref().map(fsx::display)})
}

pub(crate) fn check_mods_root(path: &Path) -> Result<()> {
    ModRoot::check(path).map(drop)
}

fn load_inventory(store: &Store, data: &Path) -> Result<Inventory> {
    store.check()?;
    let data = fsx::strict(data).context("ARSENAL_SOURCE 无法安全打开选定的 Arsenal 配置")?;
    ensure!(
        !data.starts_with(&store.root),
        "ARSENAL_SOURCE 源配置不能位于目标资料库"
    );
    let (source, bytes) = Snapshot::open(&data)?;
    let document = Document::parse(&bytes)?;
    Ok(Inventory { source, document })
}

pub fn inspect(store: &Store, data: &Path) -> Result<(Inventory, Value)> {
    let inventory = load_inventory(store, data)?;
    let document = &inventory.document;
    let profiles = document
        .ordered_profiles()
        .into_iter()
        .enumerate()
        .map(|(index, key)| {
            let profile = &document.mods_list[key];
            let (name, issue) = match profile_name(profile, key, index) {
                Ok(name) => (name, None),
                Err(_) => {
                    let raw = profile
                        .label
                        .as_ref()
                        .and_then(Value::as_str)
                        .unwrap_or(key);
                    let short: String =
                        raw.chars().filter(|ch| !ch.is_control()).take(80).collect();
                    let name = if short.trim().is_empty() {
                        format!("第 {} 套预设", index + 1)
                    } else {
                        short
                    };
                    (name, Some("名称不符合迁入要求"))
                }
            };
            let count = profile
                .mods
                .iter()
                .filter(|item| item.get("type").and_then(Value::as_str) != Some("separator"))
                .count();
            json!({"key":key,"name":name,"modCount":count,"issue":issue})
        })
        .collect::<Vec<_>>();
    let root = document
        .user_mods_dir
        .as_ref()
        .and_then(Value::as_str)
        .and_then(|path| source::local_existing(Path::new(path), true))
        .filter(|root| !fsx::overlap(root, &store.root));
    let selected = profile_hint(document, document.selected_profile.as_ref());
    let deployed = deployed_profile_hint(document);
    Ok((
        inventory,
        json!({"profiles":profiles,"selectedProfile":selected,
        "deployedProfile":deployed,"suggestedModsRoot":root.as_deref().map(fsx::display)}),
    ))
}

fn profile_hint(document: &Document, key: Option<&Value>) -> Option<String> {
    key.and_then(Value::as_str)
        .filter(|key| !key.trim().is_empty() && document.mods_list.contains_key(*key))
        .map(str::to_owned)
}

fn deployed_profile_hint(document: &Document) -> Option<String> {
    profile_hint(document, document.deployed_profile.as_ref())
        .filter(|_| document.deployment_confirmed)
}

fn profile_name(profile: &source::SourceProfile, key: &str, index: usize) -> Result<String> {
    let invalid = || format!("ARSENAL_PROFILE 第 {} 个源预设的名称无效", index + 1);
    let label = match &profile.label {
        Some(label) => label.as_str().with_context(invalid)?,
        None => key,
    };
    model::label(label).with_context(invalid)
}

pub fn preview_inventory(
    store: &Store,
    inventory: &Inventory,
    mods: &Path,
    profile_keys: Option<&[String]>,
    top: Option<bool>,
) -> Result<(Migration, Value)> {
    store.check()?;
    inventory.source.verify()?;
    let document = &inventory.document;
    let chosen = profile_keys.map(|keys| keys.iter().map(String::as_str).collect::<BTreeSet<_>>());
    if let Some(keys) = &chosen {
        ensure!(
            !keys.is_empty()
                && profile_keys.is_some_and(|original| original.len() == keys.len())
                && keys.iter().all(|key| document.mods_list.contains_key(*key)),
            "ARSENAL_PROFILES 请至少选择一个有效且不重复的源预设"
        );
    }
    let mount_guard = ModRoot::check(mods)?;
    let mods = fsx::directory(mods).context("ARSENAL_ROOT 无法安全打开选定的 MOD 库目录")?;
    ensure!(
        !fsx::overlap(&mods, &store.root) && !mount_guard.game_like(&mods),
        "ARSENAL_ROOT MOD 库不能与资料库或游戏目录重叠"
    );
    let mods_id = fsx::directory_id(&mods)?;
    let top = top
        .or(document.set_top_priority)
        .context("ORDER_REQUIRED 源配置缺少排序方向，请确认源界面优先级")?;
    let library = document.library()?;
    let mut resolved_library = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut profiles = Vec::new();
    for (profile_index, profile_key) in document.ordered_profiles().into_iter().enumerate() {
        if chosen
            .as_ref()
            .is_some_and(|keys| !keys.contains(profile_key))
        {
            continue;
        }
        let profile = &document.mods_list[profile_key];
        let name = profile_name(profile, profile_key, profile_index)?;
        let mut section = String::new();
        let mut rows = Vec::new();
        for (source_rank, raw) in profile.mods.iter().enumerate() {
            if raw.get("type").and_then(Value::as_str) == Some("separator") {
                section = raw
                    .get("label")
                    .and_then(Value::as_str)
                    .and_then(|label| model::label(label).ok())
                    .unwrap_or_default();
                continue;
            }
            let row = SourceRow::deserialize(raw).with_context(|| {
                format!(
                    "ARSENAL_ROW 「{name}」第 {} 行的成员或选项格式无效",
                    source_rank + 1
                )
            })?;
            let source = if let Some((&key, &definition)) =
                row.uuid.as_deref().and_then(|id| library.get_key_value(id))
            {
                used.insert(key);
                let details = match resolved_library.entry(key) {
                    std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(LibraryRow::deserialize(definition).with_context(|| {
                            format!(
                                "ARSENAL_ROW 「{name}」第 {} 行引用的共享库成员或选项格式无效",
                                source_rank + 1
                            )
                        })?)
                    }
                };
                Some(&*details)
            } else {
                None
            };
            rows.push(draft_row(
                &mods,
                &row,
                source,
                profile_index,
                source_rank,
                &section,
                document.mods_library.is_some(),
            )?);
        }
        if top {
            rows.reverse();
        }
        profiles.push(DraftProfile {
            key: profile_key.to_owned(),
            name,
            rows,
        });
    }
    let subset = (profiles.len() != document.mods_list.len())
        .then(|| profiles.iter().map(|profile| profile.key.clone()).collect());
    let mut migration = Migration {
        source: inventory.source.clone(),
        mods,
        mods_id,
        rev: store.state.rev,
        store_id: store.state.id.clone(),
        top,
        selected: profile_hint(document, document.selected_profile.as_ref()),
        deployed: deployed_profile_hint(document),
        subset,
        profiles,
        mappings: BTreeMap::new(),
        unused: library.len() - used.len(),
        prepared: None,
    };
    let pending = migration.mapping_decisions();
    let view = if pending.is_empty() {
        migration.prepare(store)?;
        plan::view(store, &migration)?
    } else {
        migration.mapping_view(&pending)
    };
    Ok((migration, view))
}

fn draft_row(
    mods: &Path,
    row: &SourceRow,
    source: Option<&LibraryRow>,
    profile_index: usize,
    source_rank: usize,
    section: &str,
    shared: bool,
) -> Result<DraftRow> {
    let name = source
        .and_then(|source| source.label.as_deref())
        .or(row.label.as_deref())
        .and_then(|label| model::label(label).ok())
        .unwrap_or_else(|| format!("源成员 {}", source_rank + 1));
    let description = source
        .and_then(|source| source.description.clone())
        .or_else(|| row.description.clone());
    let definition = source.and_then(|item| item.path.as_deref());
    let direct = row.path.as_deref();
    let chosen = definition.or(direct);
    let path = if row.kind.as_deref().is_some_and(|kind| kind != "mod") {
        Err("未知的源成员类型，需手动导入或跳过。".to_owned())
    } else if shared && source.is_none() {
        Err("共享库里找不到源成员 ID。".to_owned())
    } else if definition
        .zip(direct)
        .is_some_and(|(a, b)| a.replace('\\', "/") != b.replace('\\', "/"))
    {
        Err("源成员路径与共享库路径不一致，请修正来源或跳过。".to_owned())
    } else if let Some(chosen) = chosen {
        source::resolve_path(mods, chosen).map_err(|error| error.to_string())
    } else {
        Err("源记录未提供 MOD 目录。".to_owned())
    };
    let mapping = if matches!(path, Ok(MappedPath::Candidate(_))) {
        Some(format!("mapping:{}", model::digest(&chosen)?))
    } else {
        None
    };
    Ok(DraftRow {
        key: format!("r{profile_index}:{source_rank}"),
        name,
        description,
        source_id: row.uuid.clone(),
        source_rank,
        section: section.to_owned(),
        enabled: row.enabled.as_ref().and_then(Value::as_bool),
        path,
        mapping,
        options: [
            row.options_config.clone().unwrap_or_default(),
            row.options.clone().unwrap_or_default(),
            source
                .and_then(|item| item.options.clone())
                .unwrap_or_default(),
        ],
        source_metadata: source::arsenal_source(row, source),
    })
}

pub fn confirm_mappings(
    store: &Store,
    migration: &mut Migration,
    resolutions: &BTreeMap<String, String>,
) -> Result<Value> {
    migration.verify(store)?;
    let pending = migration.mapping_decisions();
    ensure!(
        !pending.is_empty() && migration.prepared.is_none(),
        "ARSENAL_MAPPING 当前预览没有未确认的来源映射"
    );
    validate_answers(&pending, resolutions)?;
    migration.mappings.clone_from(resolutions);
    if let Err(error) = migration.prepare(store) {
        migration.mappings.clear();
        return Err(error);
    }
    plan::view(store, migration)
}

fn validate_answers(decisions: &[Decision], resolutions: &BTreeMap<String, String>) -> Result<()> {
    ensure!(
        decisions.len() == resolutions.len()
            && decisions.iter().all(|decision| resolutions
                .get(&decision.key)
                .is_some_and(|answer| decision.choices.iter().any(|choice| &choice.id == answer))),
        "ARSENAL_DECISIONS 请完成并核对当前预览里的决策"
    );
    Ok(())
}

impl Migration {
    pub(crate) fn verify_snapshot(&self, store: &Store) -> Result<()> {
        self.verify(store)
    }
    fn verify(&self, store: &Store) -> Result<()> {
        store.check()?;
        ensure!(
            self.store_id == store.state.id && self.rev == store.state.rev,
            "STALE_REV 资料库已改变，请重新预览迁移"
        );
        check_mods_root(&self.mods)?;
        fsx::is_dir_id(&self.mods, self.mods_id)
            .context("ARSENAL_SOURCE_CHANGED 授权 MOD 目录已变化")?;
        self.source.verify()
    }

    fn mapping_decisions(&self) -> Vec<Decision> {
        let mut pending = BTreeMap::new();
        for row in self.profiles.iter().flat_map(|profile| &profile.rows) {
            if let (Some(key), Ok(MappedPath::Candidate(relative))) = (&row.mapping, &row.path) {
                pending.entry(key.clone()).or_insert_with(|| Decision {
                    key: key.clone(),
                    name: format!("确认迁机映射：{} → {}", row.name, relative),
                    choices: vec![
                        Answer::new("accept", "读取授权 MOD 库的同名直接子目录"),
                        Answer::new("skip", "跳过用到此来源的成员"),
                    ],
                });
            }
        }
        pending.into_values().collect()
    }

    fn mapping_view(&self, pending: &[Decision]) -> Value {
        let profiles: Vec<_> = self.profiles.iter().map(|profile| {
            let rows: Vec<_> = profile.rows.iter().enumerate().map(|(rank, row)| {
                let diff = match &row.path {
                    Ok(MappedPath::Candidate(relative)) => format!("根外路径待确认，候选目录 {relative} 尚未读取。"),
                    Ok(MappedPath::Authorized(_)) => String::new(),
                    Err(reason) => reason.clone(),
                };
                json!({"name":row.name,"enabled":row.enabled,"rank":rank,
                    "sourceRank":row.source_rank,"choiceSummary":"","diff":diff,"placement":"pending"})
            }).collect();
            json!({"key":profile.key,"name":profile.name,"rows":rows})
        }).collect();
        json!({"profiles":profiles,"decisions":pending,"warnings":["请确认根外路径映射。确认前只读取源配置。"],
            "needsMapping":true,"replay":false,"selectedSourceProfile":self.selected,"deployedSourceProfile":self.deployed,"unusedLibraryItems":self.unused})
    }

    fn prepare(&mut self, store: &Store) -> Result<()> {
        self.verify(store)?;
        let mods = ModRoot::check(&self.mods)?;
        let mut sources = Vec::<FrozenScan>::new();
        let mut scans = BTreeMap::<(String, String), Result<usize, String>>::new();
        let mut profiles = Vec::new();
        for profile in &self.profiles {
            let mut rows = Vec::new();
            for row in &profile.rows {
                let mut frozen = PreparedRow {
                    key: row.key.clone(),
                    name: row.name.clone(),
                    source_id: row.source_id.clone(),
                    source_rank: row.source_rank,
                    section: row.section.clone(),
                    enabled: row.enabled,
                    scan: None,
                    group: None,
                    options: Options::default(),
                    summary: String::new(),
                    source_options: source_options(&row.options),
                    source_metadata: row.source_metadata.clone(),
                    issue: None,
                    skipped_mapping: false,
                };
                let (relative, direct) = match (&row.path, &row.mapping) {
                    (Ok(MappedPath::Authorized(relative)), _) => (relative, false),
                    (Ok(MappedPath::Candidate(relative)), Some(key))
                        if self
                            .mappings
                            .get(key)
                            .is_some_and(|answer| answer == "accept") =>
                    {
                        (relative, true)
                    }
                    (Ok(MappedPath::Candidate(_)), _) => {
                        frozen.skipped_mapping = true;
                        frozen.issue = Some("按映射确认跳过此来源。".to_owned());
                        rows.push(frozen);
                        continue;
                    }
                    (Err(reason), _) => {
                        frozen.issue = Some(reason.clone());
                        rows.push(frozen);
                        continue;
                    }
                };
                let recipe = row.options[2]
                    .iter()
                    .chain(&row.options[1])
                    .any(|option| option.include.is_some() || option.suboptions.is_some());
                let recipe = if recipe {
                    if row.options[2].is_empty() {
                        &row.options[1][..]
                    } else {
                        &row.options[2][..]
                    }
                } else {
                    &[]
                };
                let key = (relative.clone(), model::digest(&recipe)?);
                let entry = scans.entry(key).or_insert_with(|| {
                    scan_source(
                        store,
                        &mods,
                        relative,
                        direct,
                        recipe,
                        &row.name,
                        row.description.as_deref(),
                    )
                    .map(|scan| {
                        let index = sources.len();
                        sources.push(scan);
                        index
                    })
                    .map_err(|e| e.to_string())
                });
                match entry {
                    Ok(index) => {
                        let source = &sources[*index];
                        frozen.name.clone_from(&source.scan.package.name);
                        match choices::restore(
                            &source.scan.package,
                            row.options.each_ref().map(Vec::as_slice),
                        ) {
                            Ok(options) => {
                                frozen.scan = Some(*index);
                                frozen.group = Some(source.group.clone());
                                frozen.summary = choices::summary(&source.scan.package, &options);
                                frozen.options = options;
                            }
                            Err(error) => {
                                frozen.issue = Some(format!(
                                    "来源第 {} 行选择无法对应：{error:#}",
                                    row.source_rank + 1
                                ))
                            }
                        }
                    }
                    Err(reason) => frozen.issue = Some(reason.clone()),
                }
                rows.push(frozen);
            }
            profiles.push(PreparedProfile {
                key: profile.key.clone(),
                name: profile.name.clone(),
                rows,
            });
        }
        self.verify(store)?;
        self.prepared = Some(Prepared { sources, profiles });
        Ok(())
    }
}

fn source_options(layers: &[Vec<OptionSpec>; 3]) -> Value {
    fn summarize(option: &OptionSpec, child: bool) -> Value {
        let children: Vec<_> = if child {
            Vec::new()
        } else {
            option
                .suboptions
                .iter()
                .flatten()
                .map(|option| summarize(option, true))
                .collect()
        };
        json!({"name":option.name,"enabled":option.enabled,"selected":option.selected,"suboptions":children})
    }
    let rows = layers.each_ref().map(|layer| {
        layer
            .iter()
            .map(|option| summarize(option, false))
            .collect::<Vec<_>>()
    });
    json!({"optionsConfig":rows[0],"memberOptions":rows[1],"libraryOptions":rows[2]})
}

fn scan_source(
    store: &Store,
    mods: &ModRoot<'_>,
    relative: &str,
    direct: bool,
    recipe: &[OptionSpec],
    name: &str,
    description: Option<&str>,
) -> Result<FrozenScan> {
    let path = mods.existing_path(relative, direct)?;
    let identity = fsx::directory_id(&path)?;
    let arsenal_include = if let [item] = recipe
        && item.suboptions.as_ref().is_none_or(Vec::is_empty)
        && let Some([include]) = item.include.as_deref()
    {
        source::portable_relative(include).ok()
    } else {
        None
    };
    let mut scan = store
        .scan_with_game_check(
            &path,
            |source| mods.game_like(source),
            arsenal_include.as_deref(),
        )
        .context("ARSENAL_PACKAGE 来源 MOD 未通过包结构校验")?;
    fsx::is_dir_id(&path, identity)?;
    if scan
        .package
        .warnings
        .iter()
        .any(|warning| warning.starts_with("此来源没有 manifest.json"))
    {
        scan.package.name = name.to_owned();
        if let Some(description) = description {
            scan.package.description = description.to_owned();
        }
        if !recipe.is_empty() {
            choices::synthesize(&mut scan.package, recipe)?;
        }
        scan.fingerprint = model::fingerprint(&scan.package)?;
    }
    let matched = store.matched(&scan)?;
    let loader = if let Some(id) = &matched {
        store.state.work(id)?.loader
    } else {
        model::known_loader(&scan.package)
    };
    let group = if let Some(id) = &matched {
        format!("work:{id}")
    } else if let Some(guid) = &scan.package.guid {
        format!("guid:{guid}:{loader}")
    } else {
        format!("build:{}", scan.fingerprint)
    };
    Ok(FrozenScan {
        scan,
        recipe: recipe.to_vec(),
        name: name.to_owned(),
        description: description.map(str::to_owned),
        relative: relative.to_owned(),
        direct,
        id: identity,
        matched,
        loader,
        group,
    })
}
