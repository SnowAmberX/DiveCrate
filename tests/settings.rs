mod common;

use divecrate::settings::{Panel, inspect, render};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn local_temp() -> TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/settings-tests");
    fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}

fn fixture_description(settings: &str) -> serde_json::Value {
    json!({
        "title": "Sample settings", "title_zh": "样例设置",
        "settings": settings, "version": "1.2.3", "menu_owned": ["managed"],
        "pages": [
            {"en": "Bindings", "zh": "快捷键", "keys": ["bind", "other_bind"]},
            {"en": "Settings", "zh": "设置", "keys": ["heading", "duration", "label", "style", "show", "managed"]}
        ],
        "options": [
            {"key": "heading", "type": "heading", "en": ["Header", "Explanation"], "zh": ["标题", "说明"]},
            {"key": "duration", "type": "slider", "en": ["Duration"], "zh": ["时长"], "min": 1, "max": 10, "step": 0.5, "default": 2},
            {"key": "label", "type": "multi", "en": ["Label"], "choices": [["One", "一"], ["Two", "二"], ["Three", "三"]], "default": [1, 3]},
            {"key": "style", "type": "choice", "en": "Style", "choices": [["A", "甲"], ["B", "乙"]], "default": 1},
            {"key": "show", "type": "toggle", "en": "Show", "default": true},
            {"key": "managed", "type": "toggle", "en": "Managed elsewhere"},
            {"key": "bind", "type": "key", "en": "Binding", "default": "f4"},
            {"key": "other_bind", "type": "key", "en": "Other binding"},
            {"key": "missing", "type": "toggle", "en": "Default only", "default": false},
            {"key": "unknown", "type": "custom", "en": "Unsupported"},
            {"key": "game_language", "type": "choice", "en": "Language", "choices": ["First", "Second", "Third"]}
        ]
    })
}

fn write_pair(root: &Path, id: &str, description: &serde_json::Value, values: &[u8]) {
    fs::write(
        root.join(format!("{id}_options.json")),
        serde_json::to_vec(description).unwrap(),
    )
    .unwrap();
    fs::write(root.join(format!("{id}_settings.txt")), values).unwrap();
}

const VALUES: &[u8] = b"\xef\xbb\xbfduration=3.0\r\nlabel=1,2\r\nstyle=2\nshow=true\r\nmanaged=true\r\nbind=f4\r\nother_bind=f4\r\nunknown=original\r\ngame_language=3\r\nopaque::retained\r\n#end\r\n";

fn field<'a>(panel: &'a Panel, key: &str) -> &'a divecrate::settings::Field {
    panel.fields.iter().find(|field| field.key == key).unwrap()
}

#[test]
fn desktop_copy_requires_separate_destination_and_never_overwrites_an_existing_file() {
    let mut app = common::Harness::new();
    let source = app.base.join("settings");
    let output = app.base.join("out");
    fs::create_dir(&source).unwrap();
    write_pair(
        &source,
        "demo",
        &fixture_description("demo_settings.txt"),
        VALUES,
    );
    let grant = app.grant(&source, "modSettingsRoot");
    let panels = app.ok("scanModSettings", json!({"settingsRootRef":grant}));
    let panel = &panels["panels"][0];
    let mut input = json!({
        "settingsRootRef":grant, "id":panel["id"], "digest":panel["digest"],
        "edits":{"duration":"5.5"}, "exportParentRef":app.grant(&source,"exportParent")
    });
    assert_eq!(
        app.request("saveSettingsCopy", input.clone())["error"]["code"],
        "BAD_TARGET"
    );
    input["exportParentRef"] = json!(app.grant(&output, "exportParent"));
    let rev = app.rev;
    let copy = app.send("saveSettingsCopy", input.clone(), "settings-once", rev);
    assert_eq!(copy["result"]["count"], 1, "{copy}");
    let filename = "demo_settings.txt";
    let changed = fs::read_to_string(output.join(filename)).unwrap();
    assert!(changed.contains("duration=5.5\r\n"));
    assert!(changed.contains("opaque::retained\r\n"));
    fs::write(output.join(filename), b"user edit").unwrap();
    assert_eq!(
        app.request("saveSettingsCopy", input.clone())["error"]["code"],
        "FOREIGN_TARGET"
    );
    app.reopen();
    assert_eq!(
        app.send("saveSettingsCopy", input, "settings-once", rev)["result"],
        copy["result"]
    );
    assert_eq!(app.state()["mods"], json!([]));
    assert_eq!(fs::read(output.join(filename)).unwrap(), b"user edit");
    assert_eq!(fs::read(source.join(filename)).unwrap(), VALUES);
}

#[test]
fn inspect_separates_pages_layout_defaults_and_protected_fields() {
    let root = local_temp();
    let description = fixture_description("demo_settings.txt");
    write_pair(root.path(), "demo", &description, VALUES);
    fs::write(root.path().join("unrelated_settings.txt"), b"unrecognized").unwrap();
    fs::write(root.path().join("manifest.json"), b"not a settings file").unwrap();
    let panels = inspect(root.path()).unwrap();
    assert_eq!(panels.len(), 1);
    let panel = &panels[0];
    assert_eq!(panel.name, "样例设置");
    assert!(!panel.digest.is_empty());
    assert_eq!(panel.fields[0].key, "bind");
    assert_eq!(field(panel, "bind").page.as_deref(), Some("快捷键"));
    assert!(field(panel, "bind").notice.is_some());
    assert_eq!(field(panel, "heading").description.as_deref(), Some("说明"));
    assert!(!field(panel, "heading").has_value);
    assert_eq!(field(panel, "label").choices, ["一", "二", "三"]);
    assert_eq!(field(panel, "label").default_value.as_deref(), Some("1,3"));
    assert_eq!(field(panel, "duration").step.as_deref(), Some("0.5"));
    assert!(!field(panel, "missing").has_value);
    assert_eq!(
        field(panel, "missing").default_value.as_deref(),
        Some("false")
    );
    assert!(field(panel, "managed").read_only);
    assert!(field(panel, "unknown").read_only);
    assert!(field(panel, "game_language").read_only);
}

#[test]
fn render_changes_only_validated_fields_and_leaves_the_source_unchanged() {
    let root = local_temp();
    write_pair(
        root.path(),
        "demo",
        &fixture_description("demo_settings.txt"),
        VALUES,
    );
    let panels = inspect(root.path()).unwrap();
    let digest = &panels[0].digest;
    let edits = BTreeMap::from([
        ("duration".to_owned(), "5.500".to_owned()),
        ("label".to_owned(), "3, 1, 3".to_owned()),
        ("style".to_owned(), "1".to_owned()),
        ("show".to_owned(), "false".to_owned()),
        ("bind".to_owned(), "Page Down".to_owned()),
    ]);
    let copy = render(root.path(), "demo", digest, &edits).unwrap();
    assert_eq!(copy, b"\xef\xbb\xbfduration=5.5\r\nlabel=1,3\r\nstyle=1\nshow=false\r\nmanaged=true\r\nbind=page down\r\nother_bind=f4\r\nunknown=original\r\ngame_language=3\r\nopaque::retained\r\n#end\r\n");
    assert_eq!(
        fs::read(root.path().join("demo_settings.txt")).unwrap(),
        VALUES
    );
    let edits = BTreeMap::from([
        ("label".to_owned(), String::new()),
        ("missing".to_owned(), "true".to_owned()),
    ]);
    let copy = render(root.path(), "demo", digest, &edits).unwrap();
    let copy = String::from_utf8(copy).unwrap();
    assert!(copy.contains("\r\nlabel=\r\n"));
    assert!(copy.ends_with("\r\nmissing=true\r\n#end\r\n"));
    assert_eq!(
        render(root.path(), "demo", digest, &BTreeMap::new()).unwrap(),
        VALUES
    );
}

#[test]
fn rejects_stale_evidence_protected_fields_and_invalid_control_values() {
    let root = local_temp();
    let mut description = fixture_description("demo_settings.txt");
    write_pair(root.path(), "demo", &description, VALUES);
    let digest = inspect(root.path()).unwrap().remove(0).digest;
    for (key, value) in [
        ("duration", "5.1"),
        ("duration", "0.5"),
        ("duration", "10.5"),
        ("duration", "5."),
        ("label", "0,1"),
        ("label", "1,4"),
        ("style", "0"),
        ("style", "3"),
        ("show", "yes"),
        ("show", "true\nother=malicious"),
        ("bind", "unknown-key"),
        ("bind", "f999"),
        ("bind", "\0"),
        ("heading", "1"),
        ("managed", "false"),
        ("unknown", "update"),
        ("game_language", "2"),
        ("missing_from_description", "true"),
    ] {
        let edits = BTreeMap::from([(key.to_owned(), value.to_owned())]);
        assert!(
            render(root.path(), "demo", &digest, &edits).is_err(),
            "accepted invalid synthetic field {key}"
        );
    }
    description["title_zh"] = json!("改过的说明");
    write_pair(root.path(), "demo", &description, VALUES);
    let error = render(root.path(), "demo", &digest, &BTreeMap::new()).unwrap_err();
    assert!(error.to_string().contains("SETTINGS_SOURCE_CHANGED"));
    let digest = inspect(root.path()).unwrap().remove(0).digest;
    fs::write(root.path().join("demo_settings.txt"), b"show=true\n#end\n").unwrap();
    assert!(
        render(root.path(), "demo", &digest, &BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("SETTINGS_SOURCE_CHANGED")
    );
    assert!(render(root.path(), "../demo", &digest, &BTreeMap::new()).is_err());
}

#[test]
fn unsafe_or_uninitialized_pairs_are_displayed_without_edit_authority() {
    let root = local_temp();
    let mut stale = fixture_description("stale_settings.txt");
    stale["stale"] = json!(true);
    let mut version = fixture_description("version_settings.txt");
    version["version"] = json!("unsupported");
    let cases = [
        ("stale", stale, VALUES, "SETTINGS_DESCRIPTION_STALE"),
        ("version", version, VALUES, "SETTINGS_VERSION_UNSUPPORTED"),
        (
            "outside",
            fixture_description("../demo_settings.txt"),
            VALUES,
            "SETTINGS_TARGET_MISMATCH",
        ),
        (
            "duplicate",
            fixture_description("duplicate_settings.txt"),
            b"show=true\nshow=false\n#end\n".as_slice(),
            "SETTINGS_DUPLICATE_KEY",
        ),
        (
            "empty",
            fixture_description("empty_settings.txt"),
            b"\r\n#end\r\n".as_slice(),
            "SETTINGS_NOT_INITIALIZED",
        ),
        (
            "half",
            fixture_description("half_settings.txt"),
            b"show=true\n".as_slice(),
            "SETTINGS_MISSING_END",
        ),
        (
            "trailing",
            fixture_description("trailing_settings.txt"),
            b"show=true\n#end\nother=3\n".as_slice(),
            "SETTINGS_MISSING_END",
        ),
        (
            "version_mismatch",
            fixture_description("version_mismatch_settings.txt"),
            b"show=true\nsettings_version=1.0.0\n#end\n".as_slice(),
            "SETTINGS_VERSION_MISMATCH",
        ),
        (
            "encoding",
            fixture_description("encoding_settings.txt"),
            b"show=\xff\n#end\n".as_slice(),
            "SETTINGS_ENCODING",
        ),
    ];
    for (id, description, values, _) in &cases {
        write_pair(root.path(), id, description, values);
    }
    write_pair(
        root.path(),
        "missing",
        &fixture_description("missing_settings.txt"),
        VALUES,
    );
    fs::remove_file(root.path().join("missing_settings.txt")).unwrap();
    let panels = inspect(root.path()).unwrap();
    for (id, _, _, code) in &cases {
        let panel = panels.iter().find(|panel| &panel.id == id).unwrap();
        assert!(panel.digest.is_empty());
        assert!(
            panel
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains(code)),
            "{id} produced the wrong notice"
        );
        assert!(panel.fields.iter().all(|field| field.read_only));
        assert!(render(root.path(), id, "", &BTreeMap::new()).is_err());
    }
    assert!(
        panels
            .iter()
            .find(|panel| panel.id == "missing")
            .unwrap()
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("SETTINGS_FILE_MISSING"))
    );
    let empty = panels.iter().find(|panel| panel.id == "empty").unwrap();
    assert_eq!(field(empty, "show").default_value.as_deref(), Some("true"));
    assert!(!field(empty, "show").has_value);
}

#[test]
fn mod_prefixed_versions_require_a_valid_shape_and_full_version_agreement() {
    let root = local_temp();
    let mut descriptor = fixture_description("demo_settings.txt");
    let edits = BTreeMap::from([("show".to_owned(), "false".to_owned())]);
    for version in ["sample-mod-1.2.3", "sample-mod-v1.2.3"] {
        descriptor["version"] = json!(version);
        let values = format!("show=true\nsettings_version={version}\n#end\n");
        write_pair(root.path(), "demo", &descriptor, values.as_bytes());
        let panel = inspect(root.path()).unwrap().remove(0);
        assert!(!panel.digest.is_empty());
        assert!(!field(&panel, "show").read_only);
        assert_eq!(
            render(root.path(), "demo", &panel.digest, &edits).unwrap(),
            format!("show=false\nsettings_version={version}\n#end\n").as_bytes()
        );
        assert_eq!(
            fs::read(root.path().join("demo_settings.txt")).unwrap(),
            values.as_bytes()
        );
    }

    for (version, expected_notice) in [
        ("sample--mod-v1.2.3", "SETTINGS_VERSION_UNSUPPORTED"),
        ("sample-mod-v1.2", "SETTINGS_VERSION_UNSUPPORTED"),
        ("sample-mod-v1.2.3", "SETTINGS_VERSION_MISMATCH"),
    ] {
        descriptor["version"] = json!(version);
        write_pair(
            root.path(),
            "demo",
            &descriptor,
            b"show=true\nsettings_version=other-mod-v1.2.3\n#end\n",
        );
        let panel = inspect(root.path()).unwrap().remove(0);
        assert!(panel.digest.is_empty());
        assert!(field(&panel, "show").read_only);
        assert!(panel.notice.unwrap().starts_with(expected_notice));
        let error = render(root.path(), "demo", "", &edits).unwrap_err();
        assert!(error.to_string().starts_with("SETTINGS_READ_ONLY"));
    }
}

#[test]
fn unsupported_existing_binding_remains_read_only_and_survives_other_edits() {
    let root = local_temp();
    let initial = b"bind=unknownbinding\nshow=true\n#end\n";
    write_pair(
        root.path(),
        "demo",
        &fixture_description("demo_settings.txt"),
        initial,
    );
    let panel = inspect(root.path()).unwrap().remove(0);
    let binding = field(&panel, "bind");
    assert!(binding.has_value);
    assert!(binding.read_only);
    assert_eq!(
        binding.notice.as_deref(),
        Some("现有值与支持的格式不一致，保留原值。")
    );
    assert!(!field(&panel, "show").read_only);
    let binding_edit = BTreeMap::from([("bind".to_owned(), "f4".to_owned())]);
    let error = render(root.path(), "demo", &panel.digest, &binding_edit).unwrap_err();
    assert!(error.to_string().starts_with("SETTINGS_READ_ONLY"));
    let show_edit = BTreeMap::from([("show".to_owned(), "false".to_owned())]);
    assert_eq!(
        render(root.path(), "demo", &panel.digest, &show_edit).unwrap(),
        b"bind=unknownbinding\nshow=false\n#end\n"
    );
    assert_eq!(
        fs::read(root.path().join("demo_settings.txt")).unwrap(),
        initial
    );
}

#[test]
#[ignore = "requires DIVECRATE_MOD_SETTINGS_FIXTURES naming the authorized local settings directory"]
fn local_settings_formats_cover_five_mods_and_fifty_two_declared_values() {
    let root = PathBuf::from(
        std::env::var_os("DIVECRATE_MOD_SETTINGS_FIXTURES").expect("authorized fixture directory"),
    );
    let panels = inspect(&root).unwrap();
    let supported = [
        ("KillFeedback", 24usize, 0),
        ("stratagem_hotkeys", 12, 1),
        ("helmet_headlamp_debug", 3, 0),
        ("super_beacon", 9, 0),
        ("mod_lag_finder", 4, 0),
    ];
    let mut count = 0;
    for (id, expected_values, allowed_unsupported_bindings) in supported {
        let panel = panels.iter().find(|panel| panel.id == id).unwrap();
        assert!(
            !panel.digest.is_empty(),
            "fixture panel unavailable for {id}"
        );
        let actual = panel.fields.iter().filter(|field| field.has_value).count();
        assert_eq!(
            actual, expected_values,
            "declared value count differs for {id}"
        );
        let protected: Vec<_> = panel
            .fields
            .iter()
            .filter(|field| field.has_value && field.read_only)
            .collect();
        assert!(
            protected.len() <= allowed_unsupported_bindings
                && protected.iter().all(|field| {
                    field.kind == "key"
                        && field.notice.as_deref() == Some("现有值与支持的格式不一致，保留原值。")
                }),
            "unexpected protected configuration for {id}"
        );
        count += actual;
    }
    assert_eq!(count, 52);
}
