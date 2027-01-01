use super::*;
use tempfile::TempDir;

fn area() -> Result<TempDir> {
    if cfg!(windows) {
        let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/publication-tests");
        fs::create_dir_all(&at)?;
        Ok(tempfile::tempdir_in(at)?)
    } else {
        Ok(tempfile::tempdir()?)
    }
}

fn sample(store: &Store) -> Result<Plan> {
    let hash = hex::encode(Sha256::digest(b"example"));
    fs::write(store.object(&hash)?, b"example")?;
    Ok(Plan {
        profile_id: "pid".into(),
        profile_name: "testing".into(),
        actions: vec![plan::Action {
            output: "1234567890abcdef.patch_0".into(),
            source: "source".into(),
            mod_id: "mid".into(),
            build_id: "bid".into(),
            mod_name: "demo".into(),
            sha256: hash,
            size: 7,
        }],
        findings: vec![],
        groups: 1,
        bytes: 7,
        resources: 1,
        unique: 1,
        enabled: 1,
    })
}

#[test]
fn unknown_entries_and_replaced_staging_are_neither_published_nor_cleaned() -> Result<()> {
    for where_added in ["root", "data", "replaced"] {
        let tmp = area()?;
        let parent = tmp.path().join("out");
        fs::create_dir(&parent)?;
        let store = Store::open(&tmp.path().join("library"), true)?;
        let d = plan::destination(&store, &parent, "copy")?;
        let rec = prepare(&store, &d, "k", "intent", Content::Mods(&sample(&store)?))?;
        let stage = parent.join(rec.staging());
        if where_added == "replaced" {
            fs::rename(&stage, parent.join("original"))?;
            fs::create_dir(&stage)?;
        }
        let private = if where_added == "data" {
            stage.join("data/private")
        } else {
            stage.join("private")
        };
        fs::write(&private, b"mine")?;
        assert!(publish_ready(&store, &parent, &rec).is_err());
        assert!(!parent.join("copy").exists());
        assert_eq!(fs::read(&private)?, b"mine");
        let id = rec.id.clone();
        drop(store);
        let store = Store::open(&tmp.path().join("library"), false)?;
        assert_eq!(pending_list(&store)?[0]["receiptId"], id);
        assert!(resolve(&store, &id, Some(&parent), "verify", "verify-attempt").is_err());
        resolve(&store, &id, None, "dismiss", "give-up")?;
        assert!(pending_list(&store)?.is_empty());
        assert!(store.replay("k", "intent").is_err());
        assert_eq!(fs::read(&private)?, b"mine");
    }
    Ok(())
}

#[test]
fn published_before_receipt_reopens_checks_parent_and_cannot_be_written_twice() -> Result<()> {
    let tmp = area()?;
    let parent = tmp.path().join("out");
    fs::create_dir(&parent)?;
    let store = Store::open(&tmp.path().join("library"), true)?;
    let d = plan::destination(&store, &parent, "copy")?;
    let rec = prepare(&store, &d, "job", "intent", Content::Mods(&sample(&store)?))?;
    publish_ready(&store, &parent, &rec)?;
    drop(store);
    let store = Store::open(&tmp.path().join("library"), false)?;
    let original = fsx::directory_id(&parent.join("copy"))?;
    assert!(store.replay("job", "intent").is_err());
    assert!(resolve(&store, &rec.id, Some(tmp.path()), "decision", "check").is_err());
    assert_eq!(
        resolve(&store, &rec.id, Some(&parent), "decision", "check")?["verified"],
        true
    );
    assert_eq!(store.replay("job", "intent")?, Some(rec.summary));
    assert_eq!(fsx::directory_id(&parent.join("copy"))?, original);
    assert!(pending_list(&store)?.is_empty());
    assert_eq!(store.state.rev, 1);
    Ok(())
}

#[test]
fn replaced_or_modified_settings_copy_is_never_adopted() -> Result<()> {
    for replace in [false, true] {
        let tmp = area()?;
        let parent = tmp.path().join("out");
        fs::create_dir(&parent)?;
        let store = Store::open(&tmp.path().join("library"), true)?;
        let d = plan::destination(&store, &parent, "demo_settings.txt")?;
        let content = Content::Settings {
            bytes: b"show=true",
            count: 1,
        };
        let rec = prepare(&store, &d, "job", "intent", content)?;
        publish_ready(&store, &parent, &rec)?;
        let target = parent.join(&d.name);
        if replace {
            fs::rename(&target, parent.join("old"))?;
            fs::write(&target, b"show=true")?;
        } else {
            fs::write(&target, b"show=fake")?;
        }
        let expected = fs::read(&target)?;
        drop(store);
        let store = Store::open(&tmp.path().join("library"), false)?;
        assert!(resolve(&store, &rec.id, Some(&parent), "decision", "check").is_err());
        assert_eq!(pending_list(&store)?.len(), 1);
        assert_eq!(fs::read(&target)?, expected);
    }
    Ok(())
}
