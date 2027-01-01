use super::*;
use crate::deploy::tests::{PatchFixture, contains_error, edit, install, new_fixture};
use tempfile::TempDir;

const ARCHIVE: &str = "9ba626afa44a3aa3";
const PATCH: &str = "9ba626afa44a3aa3.patch_0";

pub(super) struct Fixture {
    root: TempDir,
    pub(super) game: PathBuf,
    library: PathBuf,
    pub(super) store: Store,
    pub(super) first: String,
    pub(super) second: String,
}

fn steam_install(base: &Path) -> Result<PathBuf> {
    let steamapps = base.join("steamapps");
    let game = steamapps.join("common/Helldivers 2");
    fs::create_dir_all(game.join("bin"))?;
    fs::create_dir_all(game.join("data"))?;
    fs::write(
        steamapps.join("appmanifest_553850.acf"),
        r#""AppState" { "appid" "553850" "installdir" "Helldivers 2" }"#,
    )?;
    fs::write(
        game.join("bin/helldivers2.exe"),
        b"MZ synthetic deployment target",
    )?;
    fs::write(game.join("data/bundles.nxa"), b"fixture bundle index")?;
    fs::write(game.join("data/bundles.00.nxa"), b"fixture segment")?;
    Ok(game)
}

impl Fixture {
    pub(super) fn new() -> Result<Self> {
        let root = new_fixture()?;
        let game = steam_install(&root.path().join("steam"))?;
        let library = root.path().join("library");
        let mut store = Store::open(&library, true)?;
        let first = install(
            &mut store,
            root.path(),
            "First",
            PatchFixture::new(ARCHIVE, 17),
            true,
        )?;
        let second = install(
            &mut store,
            root.path(),
            "Second",
            PatchFixture::new(ARCHIVE, 32),
            false,
        )?;
        let checked = inspect_target(&store, &game.join("bin"))?;
        bind_target(
            &store,
            &game.join("data"),
            checked["digest"].as_str().unwrap(),
            "bind",
            "bind",
        )?;
        Ok(Self {
            root,
            game,
            library,
            store,
            first,
            second,
        })
    }

    pub(super) fn preview(&mut self, op: Operation) -> Result<GamePreview> {
        prepare_preview(&mut self.store, op, false, &mut || Ok(()))
    }

    pub(super) fn apply(&mut self, plan: GamePreview) -> Result<Value> {
        commit(&mut self.store, plan, &mut || Ok(()), &mut |_| Ok(()))
    }

    pub(super) fn switch(&mut self, id: Option<String>) -> Result<()> {
        edit(&mut self.store, |state| {
            for member in &mut state.current_mut()?.members {
                member.enabled = id.as_deref() == Some(member.mod_id.as_str());
            }
            if let Some(id) = id {
                state.current_mut()?.set(&id, true);
            }
            Ok(())
        })
    }

    pub(super) fn reopen(self) -> Result<Self> {
        let Self {
            root,
            game,
            library,
            store,
            first,
            second,
        } = self;
        drop(store);
        let store = Store::open(&library, false)?;
        Ok(Self {
            root,
            game,
            library,
            store,
            first,
            second,
        })
    }

    pub(super) fn patch(&self) -> PathBuf {
        self.game.join("data").join(PATCH)
    }
}

#[test]
fn game_binding_preview_apply_repeat_switch_and_purge_survive_reopen() -> Result<()> {
    let mut f = Fixture::new()?;
    let ignored = f.game.join("data/other-custom-file.txt");
    fs::write(&ignored, b"untouched custom file")?;
    let first_build = f.store.state.work(&f.first)?.selected.build_id.clone();
    let plan = f.preview(Operation::Apply)?;
    assert_eq!(plan.summary()["stats"]["create"], 1);
    assert_eq!(plan.files(0)["items"][0]["mode"], "hardLink");
    assert!(!f.game.join(CONTROL).exists());
    assert!(!f.patch().exists());
    drop(plan);
    assert!(!f.game.join(CONTROL).exists());

    let plan = f.preview(Operation::Apply)?;
    let result = f.apply(plan)?;
    assert_eq!(result["cleanupPending"], false);
    let view = Game::open(&f.store)?.load(&f.store)?;
    let owned = &view.active.unwrap().files[PATCH];
    let source = f.store.object(&owned.wanted.data.hash)?;
    assert_eq!(backend::file_key(&f.patch())?, backend::file_key(&source)?);
    assert_eq!(fsx::file_id(&fsx::plain(&source, false)?)?.links, 2);
    contains_error(protect_build(&f.store, &first_build), "IN_USE");

    let mut f = f.reopen()?;
    assert_eq!(status(&f.store)?["managed"], 1);
    let second_target = steam_install(&f.root.path().join("another-steam"))?;
    let second_digest = inspect_target(&f.store, &second_target)?["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    contains_error(
        bind_target(
            &f.store,
            &second_target,
            &second_digest,
            "blocked-switch",
            "bind",
        ),
        "IN_USE",
    );
    assert!(!second_target.join(CONTROL).exists());
    let repeat = f.preview(Operation::Apply)?;
    assert_eq!(repeat.summary()["stats"]["keep"], 1);
    assert_eq!(f.apply(repeat)?["noOp"], true);
    f.switch(Some(f.second.clone()))?;
    let replacement = f.preview(Operation::Apply)?;
    assert_eq!(replacement.summary()["stats"]["replace"], 1);
    f.apply(replacement)?;
    protect_build(&f.store, &first_build)?;
    assert_eq!(fsx::file_id(&fsx::plain(&source, false)?)?.links, 1);

    f.switch(None)?;
    let purge = f.preview(Operation::Purge)?;
    assert_eq!(purge.summary()["stats"]["remove"], 1);
    assert_eq!(f.apply(purge)?["cleanupPending"], false);
    assert!(!f.patch().exists());
    assert_eq!(fs::read(&ignored)?, b"untouched custom file");
    assert_eq!(status(&f.store)?["managed"], 0);
    assert_eq!(
        fs::read(f.game.join("data/bundles.nxa"))?,
        b"fixture bundle index"
    );
    let first_id = Game::open(&f.store)?.id;
    bind_target(&f.store, &second_target, &second_digest, "second", "bind")?;
    assert_ne!(Game::open(&f.store)?.id, first_id);
    let first_digest = inspect_target(&f.store, &f.game)?["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    bind_target(&f.store, &f.game, &first_digest, "first-again", "bind")?;
    assert_eq!(Game::open(&f.store)?.id, first_id);
    assert_eq!(status(&f.store)?["managed"], 0);
    assert!(f.game.join(CONTROL).exists());
    Ok(())
}

#[test]
fn foreign_companion_blocks_same_bucket_apply_and_purge() -> Result<()> {
    let mut f = Fixture::new()?;
    let foreign = f.game.join("data/9ba626afa44a3aa3.patch_88.stream");
    fs::write(&foreign, b"Arsenal fixture")?;
    contains_error(
        f.preview(Operation::Apply),
        "9ba626afa44a3aa3.patch_88.stream",
    );
    assert!(!f.game.join(CONTROL).exists());
    fs::rename(&foreign, f.root.path().join("foreign-detached"))?;
    let plan = f.preview(Operation::Apply)?;
    f.apply(plan)?;
    let before = fs::read(f.patch())?;
    fs::write(&foreign, b"Arsenal fixture")?;
    contains_error(f.preview(Operation::Purge), "FOREIGN_TARGET");
    assert_eq!(fs::read(f.patch())?, before);
    assert_eq!(fs::read(foreign)?, b"Arsenal fixture");
    Ok(())
}

#[test]
fn a_running_game_and_a_changed_target_prevent_the_first_write() -> Result<()> {
    let mut f = Fixture::new()?;
    let plan = f.preview(Operation::Apply)?;
    contains_error(
        commit(&mut f.store, plan, &mut || Err(Running.into()), &mut |_| {
            Ok(())
        }),
        "TARGET_RUNNING",
    );
    assert!(!f.game.join(CONTROL).exists());
    let before = f.preview(Operation::Apply)?;
    let data = f.game.join("data");
    fs::rename(&data, f.root.path().join("old-data"))?;
    fs::create_dir(&data)?;
    fs::write(data.join("bundles.nxa"), b"replacement index")?;
    fs::write(data.join("bundles.00.nxa"), b"replacement segment")?;
    contains_error(f.apply(before), "TARGET_CHANGED");
    assert!(!f.game.join(CONTROL).exists());
    assert!(!f.patch().exists());
    Ok(())
}

#[test]
fn recovery_after_reopen_pauses_while_running_then_rolls_back_owned_paths() -> Result<()> {
    let mut f = Fixture::new()?;
    let first = f.preview(Operation::Apply)?;
    f.apply(first)?;
    let original = fs::read(f.patch())?;
    f.switch(Some(f.second.clone()))?;
    let replace = f.preview(Operation::Apply)?;
    contains_error(
        commit(&mut f.store, replace, &mut || Ok(()), &mut |p| {
            if p == Point::AfterPublish {
                Err(Interrupted.into())
            } else {
                Ok(())
            }
        }),
        "ISOLATED_INTERRUPTED",
    );
    let mut f = f.reopen()?;
    assert_eq!(status(&f.store)?["pending"], true);
    contains_error(f.preview(Operation::Apply), "RECOVERY_REQUIRED");
    let current = fs::read(f.patch())?;
    assert_ne!(original, current);
    contains_error(
        recover(&f.store, &mut || Err(Running.into()), &mut |_| Ok(())),
        "TARGET_RUNNING",
    );
    assert_eq!(fs::read(f.patch())?, current);
    assert_eq!(
        recover(&f.store, &mut || Ok(()), &mut |_| Ok(()))?["state"],
        "rolledBack"
    );
    assert_eq!(fs::read(f.patch())?, original);
    assert_eq!(
        recover(&f.store, &mut || Ok(()), &mut |_| Ok(()))?["state"],
        "idle"
    );
    Ok(())
}

#[test]
fn committed_request_can_be_replayed_across_interrupted_cleanup() -> Result<()> {
    let mut f = Fixture::new()?;
    let deploy = f.preview(Operation::Apply)?;
    let request = DeploymentRequest {
        key: "deploy-once".into(),
        intent: "same-request".into(),
        revision: f.store.state.rev,
    };
    contains_error(
        commit_request(
            &mut f.store,
            deploy,
            Some(request),
            &mut || Ok(()),
            &mut |point| {
                if point == Point::AfterCommit {
                    Err(Interrupted.into())
                } else {
                    Ok(())
                }
            },
        ),
        "ISOLATED_INTERRUPTED",
    );
    let f = f.reopen()?;
    let recorded = f.store.replay("deploy-once", "same-request")?.unwrap();
    assert_eq!(recorded["cleanupPending"], true);
    assert!(f.patch().is_file());
    contains_error(
        f.store.replay("deploy-once", "changed-request"),
        "KEY_REUSED",
    );
    assert_eq!(
        recover(&f.store, &mut || Ok(()), &mut |_| Ok(()))?["state"],
        "committed"
    );
    let after = f.store.replay("deploy-once", "same-request")?.unwrap();
    assert_eq!(after["cleanupPending"], false);
    assert_eq!(recorded["receiptId"], after["receiptId"]);
    Ok(())
}

#[test]
fn changed_build_ownership_can_commit_without_replacing_unchanged_files() -> Result<()> {
    let mut f = Fixture::new()?;
    let first_build = f.store.state.work(&f.first)?.selected.build_id.clone();
    let same_payload = install(
        &mut f.store,
        f.root.path(),
        "Byte-identical mod",
        PatchFixture::new(ARCHIVE, 17),
        false,
    )?;
    let replacement_build = f.store.state.work(&same_payload)?.selected.build_id.clone();
    let install = f.preview(Operation::Apply)?;
    f.apply(install)?;
    let identity = fsx::file_id(&fsx::plain(&f.patch(), false)?)?;
    let modified = fs::metadata(f.patch())?.modified()?;
    let contents = fs::read(f.patch())?;
    f.switch(Some(same_payload))?;
    let comparison = comparison(&mut f.store)?;
    assert_eq!(comparison["state"], "recordOnly");
    let p = f.preview(Operation::Apply)?;
    let summary = p.summary();
    for report in [&comparison, &summary] {
        let groups = report["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert!(
            groups
                .iter()
                .any(|row| row["modId"] == f.first && row["record"] == 1)
        );
        assert!(
            groups
                .iter()
                .any(|row| row["name"] == "Byte-identical mod" && row["record"] == 1)
        );
    }
    let stats = &summary["stats"];
    assert_eq!(stats["keep"], 1);
    assert_eq!(stats["replace"], 0);
    assert_eq!(stats["recordUpdates"], 1);
    assert_eq!(p.files(0)["items"][0]["recordUpdate"], true);
    f.apply(p)?;
    assert_eq!(fsx::file_id(&fsx::plain(&f.patch(), false)?)?, identity);
    assert_eq!(fs::metadata(f.patch())?.modified()?, modified);
    assert_eq!(fs::read(f.patch())?, contents);
    protect_build(&f.store, &first_build)?;
    contains_error(protect_build(&f.store, &replacement_build), "IN_USE");
    Ok(())
}

#[test]
fn comparison_uses_receipts_across_switch_rename_empty_and_reopen() -> Result<()> {
    let mut f = Fixture::new()?;
    assert_eq!(comparison(&mut f.store)?["state"], "different");
    let apply = f.preview(Operation::Apply)?;
    assert_eq!(apply.summary()["groups"][0]["name"], "First");
    f.apply(apply)?;
    let original = f.store.state.active.clone();
    let mut f = f.reopen()?;
    assert_eq!(
        comparison(&mut f.store)?["deployed"]["profile"]["id"],
        original
    );
    edit(&mut f.store, |state| {
        state.current_mut()?.name = "Renamed".into();
        let mut other = model::Profile::new("Other");
        other.members.clone_from(&state.current_mut()?.members);
        state.active = other.id.clone();
        state.profiles.push(other);
        Ok(())
    })?;
    let other = comparison(&mut f.store)?;
    assert_eq!(other["state"], "recordOnly");
    assert_eq!(other["deployed"]["profile"]["name"], "Renamed");
    assert_eq!(other["groups"], json!([]));
    edit(&mut f.store, |state| {
        state.active = original.clone();
        Ok(())
    })?;
    assert_eq!(comparison(&mut f.store)?["state"], "matchesRecord");
    f.switch(None)?;
    let empty = comparison(&mut f.store)?;
    assert_eq!(empty["state"], "emptyWithDeployment");
    assert_eq!(empty["groups"][0]["remove"], 1);
    assert_eq!(empty["canLaunch"], false);
    assert!(f.patch().is_file());
    Ok(())
}

#[test]
fn moving_an_unchanged_mod_into_a_vacated_patch_number_does_not_remove_its_content() -> Result<()> {
    let mut f = Fixture::new()?;
    let second = f.second.clone();
    edit(&mut f.store, |state| {
        state.current_mut()?.set(&second, true);
        Ok(())
    })?;
    let installed = f.preview(Operation::Apply)?;
    f.apply(installed)?;
    let old_slot = f.game.join("data/9ba626afa44a3aa3.patch_1");
    assert!(old_slot.is_file());
    f.switch(Some(second.clone()))?;
    let overview = comparison(&mut f.store)?;
    let preview = f.preview(Operation::Apply)?.summary();
    assert_eq!(preview["stats"]["replace"], 1);
    assert_eq!(preview["stats"]["remove"], 1);
    for report in [&overview, &preview] {
        let groups = report["groups"].as_array().unwrap();
        let unchanged = groups
            .iter()
            .find(|group| group["modId"] == second)
            .unwrap();
        assert_eq!(unchanged["beforeFiles"], 1);
        assert_eq!(unchanged["afterFiles"], 1);
        assert_eq!(unchanged["contentAdded"], 0);
        assert_eq!(unchanged["contentRemoved"], 0);
        let removed = groups
            .iter()
            .find(|group| group["modId"] == f.first)
            .unwrap();
        assert_eq!(removed["beforeFiles"], 1);
        assert_eq!(removed["afterFiles"], 0);
        assert_eq!(removed["contentRemoved"], 1);
    }
    assert!(old_slot.is_file());
    Ok(())
}

#[test]
fn observed_game_operations_report_only_completed_steps_and_rollback() -> Result<()> {
    use super::progress::{DeploymentPhase as Phase, DeploymentProgress, DeploymentProgressUpdate};

    let mut fixture = Fixture::new()?;
    let progress = DeploymentProgress::default();
    let run = |fixture: &mut Fixture, operation: Operation, failure: Option<Point>| {
        let preview = fixture.preview(operation).unwrap();
        let mut reporter = progress.report(Some(&preview.plan.stats));
        let mut observed = Vec::new();
        let result = commit(&mut fixture.store, preview, &mut || Ok(()), &mut |point| {
            reporter.update(point);
            if let Some(update) = progress.snapshot() {
                observed.push(update);
            }
            ensure!(failure != Some(point), "synthetic progress failure");
            Ok(())
        });
        drop(reporter);
        assert!(progress.snapshot().is_none());
        (result, observed)
    };
    let update = |phase, files| DeploymentProgressUpdate { phase, files };
    let (applied, events) = run(&mut fixture, Operation::Apply, None);
    applied?;
    assert!(events.contains(&update(Phase::Preparing, Some((1, 1)))));
    assert!(events.contains(&update(Phase::Publishing, Some((0, 1)))));
    assert!(events.contains(&update(Phase::Publishing, Some((1, 1)))));
    assert!(events.contains(&update(Phase::Verifying, None)));
    assert!(events.contains(&update(Phase::Finishing, None)));
    let original = fs::read(fixture.patch())?;

    let (same, events) = run(&mut fixture, Operation::Apply, None);
    assert_eq!(same?["noOp"], true);
    assert!(events.is_empty());

    fixture.switch(Some(fixture.second.clone()))?;
    let (failed, events) = run(&mut fixture, Operation::Apply, Some(Point::BeforePublish));
    contains_error(failed, "synthetic progress failure");
    assert!(events.contains(&update(Phase::MovingOld, Some((1, 1)))));
    assert!(!events.contains(&update(Phase::Publishing, Some((1, 1)))));
    assert_eq!(events.last(), Some(&update(Phase::RollingBack, None)));
    assert_eq!(fs::read(fixture.patch())?, original);

    let (cleared, events) = run(&mut fixture, Operation::Purge, None);
    cleared?;
    assert!(events.contains(&update(Phase::MovingOld, Some((1, 1)))));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.phase, Phase::Preparing | Phase::Publishing))
    );
    assert!(!fixture.patch().exists());
    Ok(())
}

#[test]
fn launch_requires_current_receipt_clean_files_and_a_closed_game() -> Result<()> {
    use std::cell::Cell;

    let mut f = Fixture::new()?;
    let calls = Cell::new(0);
    let mut client = |_| {
        Ok(|| {
            calls.set(calls.get() + 1);
            Ok(())
        })
    };
    contains_error(
        launch::verify_and_launch(&mut f.store, &mut || Ok(()), &mut client),
        "DEPLOYMENT_DIFFERS",
    );
    let apply = f.preview(Operation::Apply)?;
    f.apply(apply)?;
    let mut guards = 0;
    contains_error(
        launch::verify_and_launch(
            &mut f.store,
            &mut || {
                guards += 1;
                if guards == 2 {
                    Err(Running.into())
                } else {
                    Ok(())
                }
            },
            &mut client,
        ),
        "TARGET_RUNNING",
    );
    let foreign = f.game.join("data/123456789abcdef0.patch_0");
    fs::write(&foreign, b"external patch")?;
    contains_error(
        launch::verify_and_launch(&mut f.store, &mut || Ok(()), &mut client),
        "FOREIGN_TARGET",
    );
    fs::remove_file(foreign)?;
    assert_eq!(calls.get(), 0);
    launch::verify_and_launch(&mut f.store, &mut || Ok(()), &mut client)?;
    assert_eq!(calls.get(), 1);
    Ok(())
}

#[test]
fn releasing_a_cleared_game_allows_a_copied_or_independent_library_to_bind() -> Result<()> {
    let mut f = Fixture::new()?;
    let never_deployed = release::release(&f.store, "never-deployed", "release", &mut || Ok(()))?;
    assert_eq!(never_deployed["released"], true);
    assert!(!f.game.join(CONTROL).exists());
    let digest = inspect_target(&f.store, &f.game)?["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    bind_target(&f.store, &f.game, &digest, "bound-again", "bind")?;
    let plan = f.preview(Operation::Apply)?;
    f.apply(plan)?;
    contains_error(
        release::release(&f.store, "in-use", "release", &mut || Ok(())),
        "IN_USE",
    );
    let purge = f.preview(Operation::Purge)?;
    f.apply(purge)?;

    let unknown = f.game.join(CONTROL).join("foreign.txt");
    fs::write(&unknown, b"unknown control entry")?;
    contains_error(
        release::release(&f.store, "blocked", "release", &mut || Ok(())),
        "FOREIGN_TARGET",
    );
    assert_eq!(fs::read(&unknown)?, b"unknown control entry");
    assert_eq!(status(&f.store)?["releasing"], false);
    fs::rename(&unknown, f.root.path().join("foreign-retained"))?;
    let mut calls = 0;
    contains_error(
        release::release(&f.store, "interrupt-release", "release", &mut || {
            calls += 1;
            if calls >= 6 {
                Err(Running.into())
            } else {
                Ok(())
            }
        }),
        "TARGET_RUNNING",
    );
    assert!(status(&f.store)?["releasing"] == true);
    let target = stored(&f.store)?.unwrap();
    assert_eq!(target.record.releasing, Some(ReleaseStatus::Cleaning));
    let tomb = f.game.join(format!(".divecrate-release-{}", target.id));
    let names = fs::read_dir(&tomb)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(names, [std::ffi::OsString::from("target.lock")]);
    let f = f.reopen()?;
    release::release(&f.store, "resume-release", "release", &mut || Ok(()))?;
    assert!(status(&f.store)?.is_null());
    assert!(!f.game.join(CONTROL).exists());

    let Fixture {
        root,
        library,
        game,
        store,
        ..
    } = f;
    drop(store);
    let copied = root.path().join("copied-library");
    fs::create_dir(&copied)?;
    fs::create_dir(copied.join("staging"))?;
    fs::create_dir(copied.join("objects"))?;
    for entry in fs::read_dir(library.join("objects"))? {
        let entry = entry?;
        fs::copy(entry.path(), copied.join("objects").join(entry.file_name()))?;
    }
    for name in ["workspace.lock", "DiveCrate.sqlite3"] {
        fs::copy(library.join(name), copied.join(name))?;
    }
    assert_ne!(backend::dir_key(&copied)?, backend::dir_key(&library)?);
    let copied_store = Store::open(&copied, false)?;
    let copied_digest = inspect_target(&copied_store, &game)?["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    bind_target(&copied_store, &game, &copied_digest, "copy-bind", "bind")?;
    release::release(&copied_store, "copy-release", "release", &mut || Ok(()))?;
    let new_store = Store::open(&root.path().join("independent-library"), true)?;
    let new_digest = inspect_target(&new_store, &game)?["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    bind_target(&new_store, &game, &new_digest, "independent", "bind")?;
    assert!(!game.join(CONTROL).exists());
    Ok(())
}

#[test]
fn release_rechecks_the_original_directory_after_the_running_guard() -> Result<()> {
    let mut f = Fixture::new()?;
    let plan = f.preview(Operation::Apply)?;
    f.apply(plan)?;
    let purge = f.preview(Operation::Purge)?;
    f.apply(purge)?;
    let control = f.game.join(CONTROL);
    let retained = f.root.path().join("known-control-directory");
    let expected_key = backend::dir_key(&control)?;
    let target_id = stored(&f.store)?.unwrap().id;
    let tomb = f.game.join(format!(".divecrate-release-{target_id}"));
    let mut calls = 0;
    contains_error(
        release::release(&f.store, "swap", "release", &mut || {
            calls += 1;
            if calls == 2 {
                fs::rename(&control, &retained)?;
                fs::create_dir(&control)?;
                fs::write(control.join("external"), b"other manager directory")?;
            }
            Ok(())
        }),
        "TARGET_CHANGED",
    );
    assert_eq!(
        fs::read(control.join("external"))?,
        b"other manager directory"
    );
    assert_eq!(backend::dir_key(&retained)?, expected_key);
    assert!(!tomb.exists());
    assert_eq!(
        stored(&f.store)?.unwrap().record.releasing,
        Some(ReleaseStatus::Planned)
    );

    fs::rename(&control, f.root.path().join("outside-owned-scope"))?;
    fs::rename(&retained, &control)?;
    release::release(&f.store, "retry-release", "release", &mut || Ok(()))?;
    assert!(!tomb.exists());
    assert!(status(&f.store)?.is_null());
    Ok(())
}
