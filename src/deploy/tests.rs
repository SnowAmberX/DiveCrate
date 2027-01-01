// All target writes originate from private TempDir fixtures owned by these tests.
use super::engine::{self, Recovery};
use super::*;
use crate::model::Options;
use crate::store::{Save, insert_scan};
use serde_json::json;
use std::fs::{self, File};
use tempfile::TempDir;

const FIRST: &str = "9ba626afa44a3aa3";
const SECOND: &str = "52232ea9b500eebe";
const FIRST_SLOT: &str = "9ba626afa44a3aa3.patch_0";

struct Fixture {
    root: TempDir,
    library: PathBuf,
    trial: Trial,
    store: Store,
    two: String,
    three: String,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = new_fixture()?;
        let library = root.path().join("library");
        let mut store = Store::open(&library, true)?;
        let trial = Trial::create(&store, &root)?;
        install(
            &mut store,
            root.path(),
            "First",
            PatchFixture {
                companion: true,
                ..PatchFixture::new(FIRST, 2)
            },
            true,
        )?;
        let two = install(
            &mut store,
            root.path(),
            "Second",
            PatchFixture::new(FIRST, 75),
            false,
        )?;
        let three = install(
            &mut store,
            root.path(),
            "Third",
            PatchFixture::new(SECOND, 100),
            false,
        )?;
        Ok(Self {
            root,
            library,
            trial,
            store,
            two,
            three,
        })
    }
    fn preview(&mut self, operation: Operation, policy: Policy) -> Result<Preview> {
        preview(&mut self.store, &self.trial, operation, policy)
    }
    fn run(&mut self, operation: Operation, policy: Policy) -> Result<Outcome> {
        let plan = self.preview(operation, policy)?;
        engine::apply(&mut self.store, &self.trial, plan, &mut |_| Ok(()))
    }
    fn replace(&mut self) -> Result<()> {
        let id = self.two.clone();
        edit(&mut self.store, |state| {
            state
                .current_mut()?
                .members
                .iter_mut()
                .for_each(|member| member.enabled = member.mod_id == id);
            Ok(())
        })
    }
    fn active(&self) -> Result<Receipt> {
        self.trial
            .load(&self.store)?
            .active
            .context("fixture expected a receipt")
    }
    fn reopen(self) -> Result<Self> {
        let Self {
            root,
            library,
            trial,
            store,
            two,
            three,
        } = self;
        drop(store);
        let store = Store::open(&library, false)?;
        let trial = Trial::open(&store, &root, &trial.id)?;
        Ok(Self {
            root,
            library,
            trial,
            store,
            two,
            three,
        })
    }
}

pub(super) fn new_fixture() -> Result<TempDir> {
    #[cfg(windows)]
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/deploy-fixtures");
    fs::create_dir_all(&base)?;
    Ok(tempfile::Builder::new()
        .prefix("case-")
        .tempdir_in(backend::fixture_root()?)?)
}

pub(super) struct PatchFixture {
    prefix: &'static str,
    number: u32,
    companion: bool,
    length: u64,
}

impl PatchFixture {
    pub(super) fn new(prefix: &'static str, number: u32) -> Self {
        Self {
            prefix,
            number,
            companion: false,
            length: 0,
        }
    }
}

pub(super) fn install(
    store: &mut Store,
    root: &Path,
    name: &str,
    patch: PatchFixture,
    enabled: bool,
) -> Result<String> {
    let PatchFixture {
        prefix,
        number,
        companion,
        length,
    } = patch;
    let directory = root.join(name);
    fs::create_dir(&directory)?;
    let filename = format!("{prefix}.patch_{number}");
    let path = directory.join(&filename);
    let mut payload = vec![0; 152];
    payload[..4].copy_from_slice(&0xf0000011_u32.to_le_bytes());
    payload[8..12].copy_from_slice(&1_u32.to_le_bytes());
    payload[72..76].copy_from_slice(&number.to_le_bytes());
    payload[80..88].copy_from_slice(&1_u64.to_le_bytes());
    fs::write(&path, &payload)?;
    if length != 0 {
        File::options().write(true).open(&path)?.set_len(length)?;
    }
    if companion {
        fs::write(directory.join(format!("{filename}.stream")), b"")?;
    }
    fs::write(
        directory.join("manifest.json"),
        json!({"Version":1,"Guid":model::id(),"Name":name}).to_string(),
    )?;
    let scanned = store.scan(&directory)?;
    let mut state = store.state.clone();
    let mut builds = Vec::new();
    let (mid, _, _) = insert_scan(
        &mut state,
        store,
        &mut builds,
        &scanned,
        &Options::default(),
        false,
    )?;
    state.current_mut()?.set(&mid, enabled);
    store.materialize(&[&scanned])?;
    store.save(Save {
        key: &model::id(),
        intent: "seed-isolated-test",
        state,
        result: json!(true),
        builds,
        migration: None,
        remove_builds: Vec::new(),
    })?;
    Ok(mid)
}

pub(super) fn edit(
    store: &mut Store,
    f: impl FnOnce(&mut model::State) -> Result<()>,
) -> Result<()> {
    let mut state = store.state.clone();
    f(&mut state)?;
    store.save(Save {
        key: &model::id(),
        intent: "edit-isolated-test",
        state,
        result: json!(true),
        builds: Vec::new(),
        migration: None,
        remove_builds: Vec::new(),
    })?;
    Ok(())
}

fn copy_policy() -> Policy {
    Policy {
        confirmed_copy: Some(CopyReason::SimulatedCrossVolume),
        ..Policy::default()
    }
}

#[test]
fn recorded_partial_copy_is_discarded_only_when_its_prefix_matches() -> Result<()> {
    for changed in [false, true] {
        let mut f = Fixture::new()?;
        let plan = f.preview(Operation::Apply, copy_policy())?;
        let first = plan.desired.keys().next().unwrap();
        let expected = &plan.desired[first];
        let data = fs::read(f.store.object(&expected.data.hash)?)?;
        let staged = f.trial.stage().join(first);
        let scope = &f.trial;
        let prefix = data[..16].to_vec();
        contains_error(
            engine::apply(&mut f.store, scope, plan, &mut |point| {
                if point == Point::CopyOpened {
                    let mut bytes = prefix.clone();
                    if changed {
                        bytes[0] ^= 0xff;
                    }
                    fs::write(&staged, bytes)?;
                    return Err(Interrupted.into());
                }
                Ok(())
            }),
            "ISOLATED_INTERRUPTED",
        );
        let f = f.reopen()?;
        if changed {
            contains_error(
                engine::recover(&f.store, &f.trial, &mut |_| Ok(())),
                "NEEDS_ATTENTION",
            );
            assert!(staged.exists());
        } else {
            assert_eq!(
                engine::recover(&f.store, &f.trial, &mut |_| Ok(()))?,
                Recovery::RolledBack
            );
            assert!(!staged.exists());
        }
        assert!(!f.trial.data().join(FIRST_SLOT).exists());
        assert!(f.trial.load(&f.store)?.active.is_none());
    }
    Ok(())
}

#[test]
fn a_file_swapped_at_rename_is_returned_only_to_a_vacant_origin() -> Result<()> {
    use backend::RenamePoint;

    for occupied in [false, true] {
        let mut f = Fixture::new()?;
        f.run(Operation::Apply, copy_policy())?;
        let name = FIRST_SLOT;
        let owned = f.active()?.files[name].clone();
        let from = f.trial.data().join(name);
        let to = f.trial.undo().join(name);
        let previous = f.root.path().join("fixture-original");
        let error = backend::move_with_hook(&from, &to, &owned, true, &mut |point| {
            match point {
                RenamePoint::BeforeRename => {
                    fs::rename(&from, &previous)?;
                    fs::write(&from, b"new external file B")?;
                }
                RenamePoint::AfterRename if occupied => {
                    fs::write(&from, b"later external file C")?;
                }
                _ => {}
            }
            Ok(())
        });
        if occupied {
            contains_error(error, "NEEDS_ATTENTION");
            assert_eq!(fs::read(&to)?, b"new external file B");
            assert_eq!(fs::read(&from)?, b"later external file C");
        } else {
            contains_error(error, "DRIFT_CHANGED");
            assert!(!to.exists());
            assert_eq!(fs::read(&from)?, b"new external file B");
        }
        assert_eq!(backend::file_key(&previous)?, owned.identity);
    }
    Ok(())
}

pub(super) fn contains_error<T>(value: Result<T>, code: &str) {
    let error = value
        .err()
        .unwrap_or_else(|| panic!("expected error {code}"));
    assert!(format!("{error:#}").contains(code), "{error:#}");
}

#[test]
fn d01_independent_buckets_reserved_first_slot_and_removal_of_old_companion() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let an = fixture.two.clone();
    let bn = fixture.three.clone();
    edit(&mut fixture.store, |state| {
        state.current_mut()?.set(&an, true);
        state.current_mut()?.set(&bn, true);
        Ok(())
    })?;
    let policy = Policy {
        reserved: BTreeMap::from([(FIRST.to_owned(), 4), (SECOND.to_owned(), 1)]),
        ..copy_policy()
    };
    let approved = fixture.preview(Operation::Apply, policy.clone())?;
    let names = approved
        .desired
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        names,
        BTreeSet::from([
            "9ba626afa44a3aa3.patch_4",
            "9ba626afa44a3aa3.patch_4.stream",
            "9ba626afa44a3aa3.patch_5",
            "52232ea9b500eebe.patch_1",
        ])
    );
    let first = engine::apply(
        &mut fixture.store,
        &fixture.trial,
        approved,
        &mut |_| Ok(()),
    )?;
    assert_eq!(first.stats.create, 4);
    let upper = fixture.active()?.files["9ba626afa44a3aa3.patch_5"]
        .wanted
        .data
        .clone();
    edit(&mut fixture.store, |state| {
        state.current_mut()?.members.first_mut().unwrap().enabled = false;
        Ok(())
    })?;
    let second = fixture.run(Operation::Apply, policy)?;
    assert_eq!(
        (second.stats.keep, second.stats.replace, second.stats.remove),
        (1, 1, 2)
    );
    let active = fixture.active()?;
    assert_eq!(active.previous, first.receipt);
    assert_eq!(active.files["9ba626afa44a3aa3.patch_4"].wanted.data, upper);
    assert!(
        !fixture
            .trial
            .data()
            .join("9ba626afa44a3aa3.patch_4.stream")
            .exists()
    );
    Ok(())
}

#[test]
fn d02_repeat_and_display_rename_do_not_rewrite_or_advance_receipt() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let success = fixture.run(Operation::Apply, copy_policy())?;
    let active = fixture.active()?;
    let actual = backend::file_key(&fixture.trial.data().join(FIRST_SLOT))?;
    edit(&mut fixture.store, |state| {
        let pid = state.active.clone();
        state.rename(&pid, "仅修改显示名称")
    })?;
    let repeat = fixture.run(Operation::Apply, copy_policy())?;
    assert_eq!(repeat.receipt, success.receipt);
    assert_eq!(fixture.active()?, active);
    assert_eq!(
        backend::file_key(&fixture.trial.data().join(FIRST_SLOT))?,
        actual
    );
    assert!(repeat.no_op);
    assert_eq!(repeat.stats.copy_bytes, 0);
    Ok(())
}

#[test]
fn d03_foreign_equal_bytes_and_external_replacement_are_refused() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let initial = fixture.preview(Operation::Apply, copy_policy())?;
    let bytes = fs::read(
        fixture
            .store
            .object(&initial.desired[FIRST_SLOT].data.hash)?,
    )?;
    let target = fixture.trial.data().join(FIRST_SLOT);
    fs::write(&target, &bytes)?;
    let collision = backend::file_key(&target)?;
    contains_error(
        fixture.run(Operation::Apply, copy_policy()),
        "FOREIGN_TARGET",
    );
    assert_eq!(backend::file_key(&target)?, collision);
    fs::rename(&target, fixture.root.path().join("external-fixture"))?;
    fixture.run(Operation::Apply, copy_policy())?;
    let old_receipt = fixture.active()?;
    fs::rename(
        &target,
        fixture.root.path().join("previously-managed-fixture"),
    )?;
    fs::write(&target, &bytes)?;
    let replacement = backend::file_key(&target)?;
    contains_error(
        fixture.run(Operation::Purge, copy_policy()),
        "DRIFT_CHANGED",
    );
    assert_eq!(fixture.active()?, old_receipt);
    assert_eq!(fs::read(&target)?, bytes);
    assert_eq!(backend::file_key(&target)?, replacement);
    Ok(())
}

#[test]
fn d04_stale_workspace_target_expiry_and_low_space_do_not_write_target() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let approved = fixture.preview(Operation::Apply, copy_policy())?;
    edit(&mut fixture.store, |state| {
        state.current_mut()?.revision += 1;
        Ok(())
    })?;
    contains_error(
        engine::apply(
            &mut fixture.store,
            &fixture.trial,
            approved,
            &mut |_| Ok(()),
        ),
        "STALE_PLAN",
    );
    let mut expired = fixture.preview(Operation::Apply, copy_policy())?;
    expired.until = Instant::now() - Duration::from_millis(1);
    contains_error(
        engine::apply(&mut fixture.store, &fixture.trial, expired, &mut |_| Ok(())),
        "STALE_PLAN",
    );
    let low = Policy {
        available_bound: Some(1),
        ..copy_policy()
    };
    let approved = fixture.preview(Operation::Apply, low)?;
    contains_error(
        engine::apply(
            &mut fixture.store,
            &fixture.trial,
            approved,
            &mut |_| Ok(()),
        ),
        "DISK_SPACE",
    );
    let approved = fixture.preview(Operation::Apply, copy_policy())?;
    let original = fixture.root.path().join("original-test-data");
    fs::rename(fixture.trial.data(), &original)?;
    fs::create_dir(fixture.trial.data())?;
    contains_error(
        engine::apply(
            &mut fixture.store,
            &fixture.trial,
            approved,
            &mut |_| Ok(()),
        ),
        "TARGET_CHANGED",
    );
    backend::require_empty(&original)?;
    backend::require_empty(&fixture.trial.data())?;
    backend::require_empty(&fixture.trial.stage())?;
    Ok(())
}

#[test]
fn d05_target_lock_and_running_gate_reject_writes_until_recovery_is_safe() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let record = fixture.trial.load(&fixture.store)?;
    let lock = fixture.trial.lock(&record)?;
    contains_error(
        fixture.preview(Operation::Apply, copy_policy()),
        "TARGET_BUSY",
    );
    drop(lock);
    let approved = fixture.preview(Operation::Apply, copy_policy())?;
    contains_error(
        engine::apply(&mut fixture.store, &fixture.trial, approved, &mut |_| {
            Err(Running.into())
        }),
        "TARGET_RUNNING",
    );
    assert!(fixture.trial.load(&fixture.store)?.pending.is_none());
    fixture.run(Operation::Apply, copy_policy())?;
    let original = fixture.active()?;
    fixture.replace()?;
    let second = fixture.preview(Operation::Apply, copy_policy())?;
    contains_error(
        engine::apply(&mut fixture.store, &fixture.trial, second, &mut |point| {
            if point == Point::AfterBackup {
                return Err(Running.into());
            }
            Ok(())
        }),
        "TARGET_RUNNING",
    );
    assert!(fixture.trial.load(&fixture.store)?.pending.is_some());
    contains_error(
        engine::recover(&fixture.store, &fixture.trial, &mut |_| Err(Running.into())),
        "TARGET_RUNNING",
    );
    assert_eq!(
        engine::recover(&fixture.store, &fixture.trial, &mut |_| Ok(()))?,
        Recovery::RolledBack
    );
    assert_eq!(fixture.active()?, original);
    Ok(())
}

#[test]
fn d06_d12_interrupted_steps_reopen_to_old_or_committed_receipt() -> Result<()> {
    for fault in [
        Point::Prepared,
        Point::StageIntent,
        Point::Staged,
        Point::BeforeBackup,
        Point::AfterBackup,
        Point::BeforePublish,
        Point::AfterPublish,
        Point::BeforeVerify,
        Point::BeforeCommit,
        Point::AfterCommit,
        Point::Cleanup,
    ] {
        let mut fixture = Fixture::new()?;
        fixture.run(Operation::Apply, copy_policy())?;
        let previous = fixture.active()?;
        fixture.replace()?;
        let next = fixture.preview(Operation::Apply, copy_policy())?;
        let mut hit = false;
        contains_error(
            engine::apply(&mut fixture.store, &fixture.trial, next, &mut |point| {
                if point == fault {
                    hit = true;
                    return Err(Interrupted.into());
                }
                Ok(())
            }),
            "ISOLATED_INTERRUPTED",
        );
        assert!(hit, "checkpoint was not reached: {fault:?}");
        let fixture = fixture.reopen()?;
        let resolved = engine::recover(&fixture.store, &fixture.trial, &mut |_| Ok(()))?;
        if matches!(fault, Point::AfterCommit | Point::Cleanup) {
            assert_eq!(resolved, Recovery::Committed);
            assert_eq!(
                fixture.active()?.previous.as_deref(),
                Some(previous.id.as_str())
            );
        } else {
            assert_eq!(resolved, Recovery::RolledBack);
            assert_eq!(fixture.active()?, previous);
        }
        let fixture = fixture.reopen()?;
        assert_eq!(
            engine::recover(&fixture.store, &fixture.trial, &mut |_| Ok(()))?,
            Recovery::Idle
        );
        backend::require_empty(&fixture.trial.stage())?;
        backend::require_empty(&fixture.trial.undo())?;
        assert_eq!(fixture.store.verify_all()?["broken"], json!([]));
    }
    Ok(())
}

#[test]
fn d06_process_termination_at_backup_publication_and_commit() -> Result<()> {
    use std::process::Command;
    for (phase, expected) in [
        ("after-backup", Recovery::RolledBack),
        ("after-publish", Recovery::RolledBack),
        ("after-commit", Recovery::Committed),
    ] {
        let mut fixture = Fixture::new()?;
        fixture.run(Operation::Apply, copy_policy())?;
        let previous = fixture.active()?.id;
        fixture.replace()?;
        let Fixture {
            root,
            library,
            trial,
            store,
            ..
        } = fixture;
        let target = trial.id.clone();
        drop(store);
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--ignored", "--exact", "deploy::tests::d06_crash_worker"])
            .env("DIVECRATE_TRIAL_CHILD_ROOT", root.path())
            .env("DIVECRATE_TRIAL_CHILD_ID", &target)
            .env("DIVECRATE_TRIAL_CHILD_STOP", phase)
            .spawn()?;
        let stop = Instant::now() + Duration::from_secs(40);
        let mark = root.path().join("crash-checkpoint");
        while !mark.exists() && Instant::now() < stop && child.try_wait()?.is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let reached = mark.exists();
        if child.try_wait()?.is_none() {
            child.kill()?;
        }
        let terminated = child.wait()?;
        assert!(
            reached && !terminated.success(),
            "child did not stop at {phase}: {terminated}"
        );
        let store = Store::open(&library, false)?;
        let trial = Trial::open(&store, &root, &target)?;
        let recovery = engine::recover(&store, &trial, &mut |_| Ok(()))?;
        let active = trial.load(&store)?.active.unwrap();
        assert_eq!(recovery, expected);
        if recovery == Recovery::Committed {
            assert_eq!(active.previous.as_deref(), Some(previous.as_str()));
        } else {
            assert_eq!(active.id, previous);
        }
        drop(store);
        let store = Store::open(&library, false)?;
        assert_eq!(
            engine::recover(&store, &trial, &mut |_| Ok(()))?,
            Recovery::Idle
        );
        backend::require_empty(&trial.stage())?;
        backend::require_empty(&trial.undo())?;
    }
    Ok(())
}

#[test]
#[ignore = "subprocess worker for the three owned crash fixtures"]
fn d06_crash_worker() -> Result<()> {
    let Some(root) = std::env::var_os("DIVECRATE_TRIAL_CHILD_ROOT") else {
        return Ok(());
    };
    let root = backend::checked_fixture_path(Path::new(&root))?;
    let target = std::env::var("DIVECRATE_TRIAL_CHILD_ID")?;
    let point = match std::env::var("DIVECRATE_TRIAL_CHILD_STOP")?.as_str() {
        "after-backup" => Point::AfterBackup,
        "after-publish" => Point::AfterPublish,
        "after-commit" => Point::AfterCommit,
        _ => anyhow::bail!("unknown fixture crash checkpoint"),
    };
    let mut store = Store::open(&root.join("library"), false)?;
    let trial = Trial::open_child(&store, &root, &target)?;
    let next = preview(&mut store, &trial, Operation::Apply, copy_policy())?;
    engine::apply(&mut store, &trial, next, &mut |actual| {
        if actual == point {
            File::create_new(root.join("crash-checkpoint"))?.sync_all()?;
            loop {
                std::thread::park();
            }
        }
        Ok(())
    })?;
    anyhow::bail!("fixture worker completed without entering its crash checkpoint")
}

#[test]
fn d07_success_followed_by_cleanup_failure_does_not_rollback_external_replacement() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.run(Operation::Apply, copy_policy())?;
    fixture.replace()?;
    let next = fixture.preview(Operation::Apply, copy_policy())?;
    let outcome = engine::apply(&mut fixture.store, &fixture.trial, next, &mut |point| {
        if point == Point::Cleanup {
            anyhow::bail!("synthetic cleanup unavailable");
        }
        Ok(())
    })?;
    assert!(outcome.cleanup_pending);
    let active = fixture.active()?;
    let path = fixture.trial.data().join(FIRST_SLOT);
    fs::rename(&path, fixture.root.path().join("moved-fixture-output"))?;
    fs::write(&path, b"third-party fixture change")?;
    let outside = backend::file_key(&path)?;
    let fixture = fixture.reopen()?;
    contains_error(
        engine::recover(&fixture.store, &fixture.trial, &mut |_| Ok(())),
        "NEEDS_ATTENTION",
    );
    assert_eq!(fixture.active()?, active);
    assert_eq!(backend::file_key(&path)?, outside);
    assert_eq!(fs::read(&path)?, b"third-party fixture change");
    assert!(fixture.trial.load(&fixture.store)?.pending.is_some());
    Ok(())
}

#[test]
fn d08_clear_uses_only_owned_receipt_and_preserves_other_files_and_profile() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.run(Operation::Apply, copy_policy())?;
    fixture.replace()?;
    let unknown = fixture.trial.data().join("unrelated_fixture.txt");
    fs::write(&unknown, b"preserve")?;
    let state = serde_json::to_vec(&fixture.store.state)?;
    let clear = fixture.run(Operation::Purge, copy_policy())?;
    assert_eq!(clear.stats.remove, 2);
    assert!(fixture.active()?.files.is_empty());
    assert_eq!(fs::read(&unknown)?, b"preserve");
    assert_eq!(serde_json::to_vec(&fixture.store.state)?, state);
    Ok(())
}

#[test]
fn d09_d13_export_is_new_directory_with_independent_file_identity() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let plan = plan::compute(&mut fixture.store)?;
    let parent = fixture.root.path().join("exports");
    fs::create_dir(&parent)?;
    let destination = plan::destination(&fixture.store, &parent, "copy")?;
    plan::export(
        &fixture.store,
        &plan,
        &destination,
        "export-fixture",
        "fixture",
    )?;
    let action = &plan.actions[0];
    let exported = parent.join("copy/data").join(&action.output);
    let object = fixture.store.object(&action.sha256)?;
    assert_ne!(backend::file_key(&exported)?, backend::file_key(&object)?);
    contains_error(
        plan::destination(&fixture.store, &parent, "copy"),
        "FOREIGN_TARGET",
    );
    assert!(fixture.trial.load(&fixture.store)?.active.is_none());
    backend::require_empty(&fixture.trial.data())?;
    Ok(())
}

#[test]
fn d15_failed_staging_keeps_old_receipt_and_requires_explicit_copy_policy() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.run(Operation::Apply, copy_policy())?;
    fixture.replace()?;
    let result = fixture.preview(Operation::Apply, Policy::default())?;
    contains_error(
        engine::apply(&mut fixture.store, &fixture.trial, result, &mut |point| {
            if point == Point::StageIntent {
                anyhow::bail!("LINK_CAPABILITY_CHANGED 模拟建链能力变化");
            }
            Ok(())
        }),
        "LINK_CAPABILITY_CHANGED",
    );
    assert!(fixture.trial.load(&fixture.store)?.pending.is_none());
    assert_eq!(fixture.active()?.files.len(), 2);
    let confirmed = Policy {
        confirmed_copy: Some(CopyReason::ConfirmedCapability),
        ..Policy::default()
    };
    let ready = fixture.preview(Operation::Apply, confirmed)?;
    assert!(ready.reasons.contains("confirmedCapability"));
    assert!(ready.stats.copy_bytes > 0);
    assert_eq!(ready.stats.linked_bytes, 0);
    engine::apply(&mut fixture.store, &fixture.trial, ready, &mut |_| Ok(()))?;
    assert_eq!(fixture.active()?.files.len(), 1);
    Ok(())
}

#[test]
fn d16_same_volume_library_rename_reopens_but_copied_workspace_cannot_claim_files() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.run(Operation::Apply, copy_policy())?;
    let receipt = fixture.active()?;
    let Fixture {
        root,
        library,
        trial,
        store,
        ..
    } = fixture;
    drop(store);
    let moved = root.path().join("moved-library");
    fs::rename(&library, &moved)?;
    let store = Store::open(&moved, false)?;
    Trial::open(&store, &root, &trial.id)?;
    assert_eq!(trial.load(&store)?.active, Some(receipt));
    drop(store);
    let copied = root.path().join("copied-library");
    fs::create_dir(&copied)?;
    fs::create_dir(copied.join("objects"))?;
    fs::create_dir(copied.join("staging"))?;
    fs::copy(
        moved.join("DiveCrate.sqlite3"),
        copied.join("DiveCrate.sqlite3"),
    )?;
    fs::copy(moved.join("workspace.lock"), copied.join("workspace.lock"))?;
    let copied = Store::open(&copied, false)?;
    contains_error(Trial::open(&copied, &root, &trial.id), "TARGET_CHANGED");
    Ok(())
}

#[test]
#[ignore = "requires real same-volume NTFS link permission in the isolated E: fixture"]
fn d11_d13_d14_real_hardlinks_convert_purge_and_detect_unknown_alias_or_shared_mutation()
-> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.run(Operation::Apply, copy_policy())?;
    let backup = fixture.active()?;
    let first = fixture.run(Operation::Apply, Policy::default())?;
    assert_eq!(first.stats.replace, 2);
    assert_eq!(first.stats.copy_bytes, 0);
    assert_eq!(
        fixture.active()?.previous.as_deref(),
        Some(backup.id.as_str())
    );
    let active = fixture.active()?;
    let owned = &active.files[FIRST_SLOT];
    let target = fixture.trial.data().join(FIRST_SLOT);
    let origin = fixture.store.object(&owned.wanted.data.hash)?;
    assert_eq!(backend::file_key(&target)?, backend::file_key(&origin)?);
    let extra = fixture.root.path().join("unknown-alias-fixture");
    fs::hard_link(&origin, &extra)?;
    contains_error(
        fixture.run(Operation::Purge, Policy::default()),
        "UNKNOWN_LINK",
    );
    assert!(target.exists());
    assert!(extra.exists());
    fs::remove_file(&extra)?;
    let repeated = fixture.run(Operation::Apply, Policy::default())?;
    assert!(repeated.no_op);
    let cleared = fixture.run(Operation::Purge, Policy::default())?;
    assert_eq!(cleared.stats.remove, 2);
    assert_eq!(fsx::file_id(&fsx::plain(&origin, true)?)?.links, 1);
    assert!(!target.exists());
    fixture.run(Operation::Apply, Policy::default())?;
    let original_receipt = fixture.active()?;
    fs::write(&target, b"shared-object mutation in disposable fixture")?;
    contains_error(
        fixture.run(Operation::Purge, Policy::default()),
        "CORRUPT_OBJECT",
    );
    assert_eq!(fixture.active()?, original_receipt);
    assert_eq!(
        fs::read(&origin)?,
        b"shared-object mutation in disposable fixture"
    );
    assert_eq!(
        fixture.store.verify_all()?["broken"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}

#[test]
#[ignore = "creates a 1 GiB synthetic patch and requires isolated same-volume link permission"]
fn d11_real_one_gibibyte_link_is_reused_by_a_second_profile() -> Result<()> {
    let root = new_fixture()?;
    let library = root.path().join("library");
    let mut store = Store::open(&library, true)?;
    let trial = Trial::create(&store, &root)?;
    let size = 1024u64 * 1024 * 1024;
    install(
        &mut store,
        root.path(),
        "Large",
        PatchFixture {
            length: size,
            ..PatchFixture::new(FIRST, 7)
        },
        true,
    )?;
    let plan = preview(&mut store, &trial, Operation::Apply, Policy::default())?;
    assert_eq!(plan.stats.linked_bytes, size);
    assert_eq!(plan.stats.copy_bytes, 0);
    assert!(plan.stats.peak_bytes < size);
    let first = engine::apply(&mut store, &trial, plan, &mut |_| Ok(()))?;
    let active = trial.load(&store)?.active.unwrap();
    let library_object = store.object(&active.files[FIRST_SLOT].wanted.data.hash)?;
    let target = trial.data().join(FIRST_SLOT);
    let identity = backend::file_key(&target)?;
    let modified = fs::metadata(&target)?.modified()?;
    assert_eq!(backend::file_key(&library_object)?, identity);
    edit(&mut store, |state| {
        let previous = state.active.clone();
        state.active = state.add("其他搭配", Some(&previous))?;
        Ok(())
    })?;
    let repeat = preview(&mut store, &trial, Operation::Apply, Policy::default())?;
    assert!(repeat.stats.profile_update);
    assert_eq!(repeat.stats.keep, 1);
    assert_eq!(
        repeat.stats.create + repeat.stats.replace + repeat.stats.remove,
        0
    );
    assert_eq!(repeat.stats.copy_bytes, 0);
    assert_eq!(repeat.stats.linked_bytes, 0);
    let repeated = engine::apply(&mut store, &trial, repeat, &mut |_| Ok(()))?;
    assert!(!repeated.no_op);
    assert_ne!(repeated.receipt, first.receipt);
    let updated = trial.load(&store)?.active.unwrap();
    assert_eq!(Some(&updated.id), repeated.receipt.as_ref());
    assert_eq!(updated.previous, first.receipt);
    assert_eq!(updated.profile.unwrap().id, store.state.active);
    assert_eq!(backend::file_key(&target)?, identity);
    assert_eq!(fs::metadata(&target)?.modified()?, modified);

    let same_profile = preview(&mut store, &trial, Operation::Apply, Policy::default())?;
    let unchanged = engine::apply(&mut store, &trial, same_profile, &mut |_| Ok(()))?;
    assert!(unchanged.no_op);
    assert_eq!(unchanged.receipt, repeated.receipt);
    let purge = preview(&mut store, &trial, Operation::Purge, Policy::default())?;
    let cleared = engine::apply(&mut store, &trial, purge, &mut |_| Ok(()))?;
    assert_eq!(cleared.stats.remove, 1);
    assert!(!target.exists());
    assert_eq!(fsx::plain(&library_object, true)?.metadata()?.len(), size);
    Ok(())
}
