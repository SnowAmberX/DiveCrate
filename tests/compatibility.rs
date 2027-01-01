use divecrate::{
    model::{self, Options},
    package,
    store::Store,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

// One 185-byte synthetic patch, created with 7-Zip -t7z -mx=3 -mtc=off -mtm=off -mta=off.
// Only a fixed 7z container is embedded here. No game or user MOD data is distributed.
#[test]
fn reads_real_seven_zip_stream_with_no_manifest() {
    let scratch = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let data=hex::decode(concat!(
        "377ABCAF271C00046A10BD1528000000000000006E00000000000000C207293EE000B800205D00087FFC15B54A0B851437",
        "A284276A054B54B284AC08531F86BF0CFC7489C2D8D6000104060001092800070B010001212101000C80B900080A0166C3091A",
        "00000501190B000000000000000000000011330039003900610062006300640065006600310032003300340035003600370038",
        "002E00700061007400630068005F0037000000190015060100200000000000"
    )).unwrap();
    let path = scratch.path().join("synthetic.7z");
    fs::write(&path, data).unwrap();
    let out = scratch.path().join("out");
    fs::create_dir(&out).unwrap();
    let pkg = package::scan(&path, &out).unwrap();
    assert_eq!(pkg.groups.len(), 1);
    assert_eq!(pkg.groups[0].resources.len(), 1);
    assert_eq!(pkg.groups[0].number, 7);
    assert_eq!(pkg.groups[0].files[0].size, 185);
}

fn scan(store: &Store, path: &Path) -> divecrate::store::Scan {
    store.scan(path).unwrap()
}

#[test]
#[ignore = "requires the two explicitly selected HUD archives and local Arsenal fixture"]
fn versions_reuse_content_and_loader_rule_is_build_specific() {
    let area = if cfg!(windows) {
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let store = Store::open(&area.path().join("Data"), true).unwrap();
    let arsenal =
        PathBuf::from(std::env::var_os("DIVECRATE_ARSENAL_MODS").expect("arsenal fixture root"));
    let current =
        PathBuf::from(std::env::var_os("DIVECRATE_HUD_FIXTURES").expect("current fixture root"));
    let previous =
        PathBuf::from(std::env::var_os("DIVECRATE_PREVIOUS_HUD").expect("previous fixture root"));
    let mdl = fs::read_dir(&arsenal)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("MDL3-3.6.0-dev.1-preview-Data-Hub-0.7_")
        })
        .unwrap();
    let mut loader = scan(&store, &mdl);
    assert!(model::known_loader(&loader.package));
    let selected = Options {
        enabled: BTreeSet::from([0, 1]),
        ..Default::default()
    };
    assert_eq!(selected.groups(&loader.package).unwrap().len(), 2);
    loader.package.groups[0].files[0].sha256 = "00".repeat(32);
    assert!(!model::known_loader(&loader.package));
    let before = scan(&store, &previous.join("HolographicHUD.rar"));
    let after = scan(&store, &current.join("HolographicHUD.rar"));
    let diff = divecrate::store::diff(&before.package, &after.package);
    assert_eq!(diff["reused"], 77);
    assert_eq!(diff["added"].as_array().unwrap().len(), 60);
    assert_eq!(diff["removed"].as_array().unwrap().len(), 60);
    assert_eq!(diff["changed"].as_array().unwrap().len(), 2);
    assert_eq!(before.package.guid, after.package.guid);
    assert_ne!(before.fingerprint, after.fingerprint);
    let suggestions = divecrate::store::recommendations(
        &before.package,
        &after.package,
        &Options {
            enabled: BTreeSet::from([0]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(suggestions.len(), 6);
    assert!(
        divecrate::store::recommendations(&before.package, &after.package, &Options::default())
            .unwrap()
            .is_empty()
    );
}
