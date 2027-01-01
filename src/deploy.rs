//! Owned deployment and recovery over independently verified target adapters.
mod backend;
mod engine;
pub(crate) mod game;
pub(crate) mod progress;
pub(crate) mod steam;
#[cfg(test)]
mod tests;

use crate::{fsx, model, plan, store::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(test)]
const SCOPE: &str = "divecrate-isolated-test-v1";
const TTL: Duration = Duration::from_secs(15 * 60);
const MARGIN: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    volume: u64,
    index: u64,
}

impl From<fsx::Identity> for Key {
    fn from(id: fsx::Identity) -> Self {
        Self {
            volume: id.volume,
            index: id.index,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
enum Mode {
    Link,
    Copy,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Data {
    hash: String,
    size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Desired {
    data: Data,
    mode: Mode,
    source: Key,
    build: String,
    path_in_build: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Owned {
    wanted: Desired,
    identity: Key,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct DeployedProfile {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Receipt {
    id: String,
    previous: Option<String>,
    files: BTreeMap<String, Owned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<DeployedProfile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OriginalDeployment {
    source: String,
    profile: DeployedProfile,
    files: BTreeMap<String, Desired>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Move {
    name: String,
    old: Option<Owned>,
    wanted: Option<Desired>,
    staged: Option<Owned>,
    stage_intent: bool,
    copy_identity: Option<Key>,
    old_intent: bool,
    new_intent: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    operation: String,
    predecessor: Option<String>,
    changes: Vec<Move>,
    retention: BTreeMap<String, Desired>,
    foreigners: BTreeMap<String, Foreign>,
    rolling_back: bool,
    request: Option<DeploymentRequest>,
    stats: Stats,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<DeployedProfile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DeploymentRequest {
    key: String,
    intent: String,
    revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Foreign {
    length: u64,
    directory: bool,
    symlink: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    library_root: Key,
    game_root: Key,
    data: Key,
    layout: Option<Layout>,
    active: Option<Receipt>,
    pending: Option<Journal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    releasing: Option<ReleaseStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<OriginalDeployment>,
    #[serde(default, skip_serializing_if = "is_false")]
    handoff_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handoff_request: Option<DeploymentRequest>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum ReleaseStatus {
    Planned,
    Cleaning,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Layout {
    anchor: Key,
    marker: Key,
    lock: Key,
    stage: Key,
    undo: Key,
}

trait Target {
    fn id(&self) -> &str;
    fn scope(&self) -> &'static str;
    fn evidence(&self) -> &str {
        ""
    }
    fn track_unrelated_entries(&self) -> bool {
        false
    }
    fn root(&self) -> &Path;
    fn data(&self) -> PathBuf;
    fn stage(&self) -> PathBuf;
    fn undo(&self) -> PathBuf;
    fn verify(&self, store: &Store, record: &Record) -> Result<()>;
    fn lock(&self, record: &Record) -> Result<fsx::ExclusiveFileLock>;
    fn load(&self, store: &Store) -> Result<Record>;
    fn save(&self, store: &Store, record: &Record) -> Result<()>;
}

#[cfg(test)]
struct Trial {
    id: String,
    fixture: PathBuf,
    root: PathBuf,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub(crate) enum Operation {
    Apply,
    Purge,
    RestoreOrigin,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
enum CopyReason {
    CrossVolume,
    CrossMount,
    ConfirmedCapability,
    #[cfg(test)]
    SimulatedCrossVolume,
}

#[derive(Clone, Default)]
struct Policy {
    reserved: BTreeMap<String, u32>,
    confirmed_copy: Option<CopyReason>,
    available_bound: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    create: usize,
    replace: usize,
    remove: usize,
    keep: usize,
    record_updates: usize,
    #[serde(default)]
    profile_update: bool,
    copy_bytes: u64,
    linked_bytes: u64,
    peak_bytes: u64,
}

pub(crate) struct Preview {
    target: String,
    operation: Operation,
    base: Option<String>,
    rev: u64,
    until: Instant,
    digest: String,
    policy: Policy,
    reasons: BTreeSet<&'static str>,
    desired: BTreeMap<String, Desired>,
    existing: BTreeMap<String, Owned>,
    foreigners: BTreeMap<String, Foreign>,
    stats: Stats,
    profile: Option<DeployedProfile>,
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    receipt: Option<String>,
    no_op: bool,
    cleanup_pending: bool,
    stats: Stats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Point {
    Guard,
    Prepared,
    StageIntent,
    CopyOpened,
    Staged,
    BeforeBackup,
    AfterBackup,
    BeforePublish,
    AfterPublish,
    BeforeVerify,
    BeforeCommit,
    AfterCommit,
    Cleanup,
    Rollback,
}

#[derive(Debug)]
struct Interrupted;
impl std::fmt::Display for Interrupted {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("ISOLATED_INTERRUPTED")
    }
}
impl std::error::Error for Interrupted {}

#[derive(Debug)]
struct Running;
impl std::fmt::Display for Running {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("TARGET_RUNNING")
    }
}
impl std::error::Error for Running {}

type Hook<'a> = &'a mut dyn FnMut(Point) -> Result<()>;

fn preview(
    store: &mut Store,
    trial: &dyn Target,
    operation: Operation,
    policy: Policy,
) -> Result<Preview> {
    let record = trial.load(store)?;
    let _lock = record
        .layout
        .as_ref()
        .map(|_| trial.lock(&record))
        .transpose()?;
    ensure!(
        record.pending.is_none(),
        "RECOVERY_REQUIRED 先核对未结束的部署"
    );
    preview_locked(store, trial, &record, operation, policy)
}

fn preview_locked(
    store: &mut Store,
    trial: &dyn Target,
    record: &Record,
    operation: Operation,
    policy: Policy,
) -> Result<Preview> {
    let mut desired = BTreeMap::new();
    let mut reasons = BTreeSet::new();
    let mut profile = None;
    if operation == Operation::RestoreOrigin {
        let origin = record
            .origin
            .as_ref()
            .context("ARSENAL_HANDOFF 当前没有可恢复的接续记录")?;
        profile = Some(origin.profile.clone());
        desired.clone_from(&origin.files);
    }
    if operation == Operation::Apply {
        let plan = plan::compute(store)?;
        ensure!(!plan.blocked(), "BLOCKED 当前预设有需要处理的项目");
        profile = Some(DeployedProfile {
            id: plan.profile_id,
            name: plan.profile_name,
        });
        let mut objects = BTreeMap::<String, (Key, Mode)>::new();
        for action in plan.actions {
            let name = shifted(&action.output, &policy.reserved)?;
            let (source, mode) = if let Some(&found) = objects.get(&action.sha256) {
                found
            } else {
                let path = store.object(&action.sha256)?;
                let id = backend::file_key(&path)?;
                let reason = if id.volume != record.data.volume {
                    Some(CopyReason::CrossVolume)
                } else if !backend::same_mount(&path, &trial.data())? {
                    Some(CopyReason::CrossMount)
                } else {
                    policy.confirmed_copy
                };
                let mode = if let Some(reason) = reason {
                    reasons.insert(match reason {
                        CopyReason::CrossVolume => "crossVolume",
                        CopyReason::CrossMount => "crossMount",
                        CopyReason::ConfirmedCapability => "confirmedCapability",
                        #[cfg(test)]
                        CopyReason::SimulatedCrossVolume => "simulatedCrossVolume",
                    });
                    Mode::Copy
                } else {
                    Mode::Link
                };
                objects.insert(action.sha256.clone(), (id, mode));
                (id, mode)
            };
            let inserted = desired.insert(
                name,
                Desired {
                    data: Data {
                        hash: action.sha256,
                        size: action.size,
                    },
                    source,
                    mode,
                    build: action.build_id,
                    path_in_build: action.source,
                },
            );
            ensure!(inserted.is_none(), "DUPLICATE_TARGET 输出路径重复");
        }
    }
    let active = record.active.as_ref().map(|r| &r.files);
    let (foreigners, existing) =
        backend::inspect_steady(store, trial, record.layout.is_some(), active, &desired)?;
    let mut stats = Stats {
        profile_update: profile.is_some()
            && profile.as_ref().map(|p| &p.id)
                != record
                    .active
                    .as_ref()
                    .and_then(|r| r.profile.as_ref())
                    .map(|p| &p.id),
        ..Stats::default()
    };
    for (name, item) in &desired {
        match existing.get(name) {
            Some(old) if same_payload(old, item) => {
                stats.keep += 1;
                if old.wanted != *item {
                    stats.record_updates += 1;
                }
                continue;
            }
            Some(_) => stats.replace += 1,
            None => stats.create += 1,
        }
        let cost = if item.mode == Mode::Copy {
            &mut stats.copy_bytes
        } else {
            &mut stats.linked_bytes
        };
        *cost = cost
            .checked_add(item.data.size)
            .context("ARITHMETIC_LIMIT 部署空间估算溢出")?;
    }
    stats.remove = existing
        .keys()
        .filter(|name| !desired.contains_key(*name))
        .count();
    if stats.create + stats.replace + stats.remove != 0 {
        let metadata = u64::try_from(stats.create + stats.replace + stats.remove)?
            .checked_mul(8192)
            .context("ARITHMETIC_LIMIT 元数据估算溢出")?;
        stats.peak_bytes = stats
            .copy_bytes
            .checked_add(metadata)
            .and_then(|n| n.checked_add(MARGIN.max(stats.copy_bytes / 20)))
            .context("ARITHMETIC_LIMIT 部署空间估算溢出")?;
    }
    let base = record.active.as_ref().map(|r| r.id.clone());
    let digest = model::digest(&(
        trial.scope(),
        trial.id(),
        trial.evidence(),
        store.state.rev,
        record.library_root,
        record.data,
        operation,
        &base,
        &desired,
        &existing,
        &foreigners,
        &policy.reserved,
        &reasons,
        &profile,
        stats,
    ))?;
    Ok(Preview {
        target: trial.id().to_owned(),
        operation,
        base,
        rev: store.state.rev,
        until: Instant::now() + TTL,
        digest,
        policy,
        reasons,
        desired,
        existing,
        foreigners,
        stats,
        profile,
    })
}

fn same_payload(old: &Owned, new: &Desired) -> bool {
    old.wanted.data == new.data && old.wanted.mode == new.mode && old.wanted.source == new.source
}

fn shifted(filename: &str, reserved: &BTreeMap<String, u32>) -> Result<String> {
    let (bucket, number, suffix) =
        filename_parts(filename).context("INVALID_OUTPUT 不支持的 patch 文件名")?;
    let number = number
        .checked_add(reserved.get(bucket).copied().unwrap_or(0))
        .context("SLOT_LIMIT patch 编号超出范围")?;
    Ok(format!("{bucket}.patch_{number}{suffix}"))
}

fn filename_parts(filename: &str) -> Option<(&str, u32, &str)> {
    let (bucket, end) = filename.split_once(".patch_")?;
    if bucket.len() != 16
        || !bucket
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    let (index, suffix) = match end.split_once('.') {
        Some((index, "gpu_resources")) => (index, ".gpu_resources"),
        Some((index, "stream")) => (index, ".stream"),
        Some(_) => return None,
        None => (end, ""),
    };
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((bucket, index.parse().ok()?, suffix))
}

fn order(name: &str, main_last: bool) -> (&str, u32, bool, &str) {
    let (archive, number, suffix) =
        filename_parts(name).expect("owned names use the canonical patch format");
    (archive, number, suffix.is_empty() == main_last, suffix)
}

fn owned_path(root: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        filename_parts(name).is_some(),
        "CORRUPT_RECEIPT 文件名越出所有权边界"
    );
    Ok(root.join(name))
}
