mod common;

use divecrate::arsenal::{
    Migration, commit, confirm_mappings, needs_review, preview, review, review_digest,
};
use divecrate::fsx;
use divecrate::model::Options;
use divecrate::store::{Save, Store, insert_scan};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

type Answers = BTreeMap<String, String>;

fn patch(path: &Path, id: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut data = vec![0_u8; 152];
    data[..4].copy_from_slice(&0xf0000011_u32.to_le_bytes());
    data[8..12].copy_from_slice(&1_u32.to_le_bytes());
    data[72..76].copy_from_slice(&id.to_le_bytes());
    data[80..84].copy_from_slice(&10_u32.to_le_bytes());
    fs::write(path, data).unwrap();
}

fn package(root: &Path, name: &str, guid: &str, number: u32) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("manifest.json"),
        json!({"Version":1,"Guid":guid,"Name":name}).to_string(),
    )
    .unwrap();
    patch(&root.join("9ba626afa44a3aa3.patch_0"), number);
}

struct Fixture {
    root: TempDir,
    data: PathBuf,
    mods: PathBuf,
    library: PathBuf,
}

impl Fixture {
    fn new(top: bool) -> Self {
        let root = common::workspace_temp();
        let data = root.path().join("hd2a_data.json");
        let mods = root.path().join("mods");
        let library = root.path().join("DiveCrateData");
        let hud = mods.join("HUD");
        fs::create_dir_all(&hud).unwrap();
        fs::write(
            hud.join("manifest.json"),
            json!({"Version":1,"Name":"HUD","Guid":"72bc901c-00e5-4cd1-9d50-d45ed39d0b25","Options":[
                {"Name":"公共主文件","Include":["Core"]},
                {"Name":"光效","Include":["Fx"],"SubOptions":[
                    {"Name":"蓝","Include":["Blue"]},
                    {"Name":"金","Include":["Gold"]}
                ]}
            ]}).to_string(),
        ).unwrap();
        for (dir, id) in [("Core", 1), ("Fx", 2), ("Gold", 3), ("Blue", 4)] {
            patch(&hud.join(dir).join("9ba626afa44a3aa3.patch_0"), id);
        }
        package(
            &mods.join("Audio"),
            "Audio",
            "9ea3ef06-de50-462e-ad2a-231899e6ad59",
            5,
        );
        let fixture = Self {
            root,
            data,
            mods,
            library,
        };
        let mut doc = fixture.document(top);
        // Exercise explicit declassification. This unrelated data must not enter any preview or receipt.
        doc["accessToken"] = json!("test-only-excluded-token");
        doc["deployedProfile"] = json!("daily");
        doc["deployed"] = json!(true);
        fixture.write(&doc);
        fixture
    }

    fn document(&self, top: bool) -> Value {
        json!({
            "librarySystemVersion":1,"setTopPriority":top,"selectedProfile":"daily","profileOrder":["daily","test"],
            "modsLibrary":[
                {"uuid":"hud","label":"HUD","path":"C:\\Mods\\HUD","options":[
                    {"name":"公共主文件","include":["Core"],"enabled":true},
                    {"name":"光效","include":["Fx"],"suboptions":[
                        {"name":"金","include":["Gold"]},{"name":"蓝","include":["Blue"]}
                    ]}
                ]},
                {"uuid":"audio","label":"Audio","path":"C:\\Mods\\Audio"}
            ],
            "modsList":{
                "daily":{"label":"日常","mods":[
                    {"uuid":"hud","enabled":true,
                        "options":[{"name":"光效","enabled":true,"selected":0}],
                        "optionsConfig":[{"name":"光效","enabled":true,"selected":1}]},
                    {"uuid":"audio","enabled":false}
                ]},
                "test":{"label":"实验","mods":[
                    {"uuid":"audio","enabled":true},
                    {"uuid":"hud","enabled":true,"options":[{"name":"光效","enabled":false,"selected":0}]}
                ]}
            }
        })
    }

    fn write(&self, document: &Value) {
        fs::write(&self.data, serde_json::to_vec_pretty(document).unwrap()).unwrap();
    }

    fn store(&self) -> Store {
        Store::open(&self.library, true).unwrap()
    }

    fn ready(&self, store: &Store) -> (Migration, Value) {
        let (mut migration, pending) = preview(store, &self.data, &self.mods, None).unwrap();
        assert_eq!(pending["needsMapping"], true);
        let answers = decisions(&pending, |_| "accept".to_owned());
        let ready = confirm_mappings(store, &mut migration, &answers).unwrap();
        assert_eq!(ready["needsMapping"], false);
        (migration, ready)
    }

    fn detach(&self) {
        fs::rename(&self.mods, self.root.path().join("offline-mods")).unwrap();
        fs::rename(&self.data, self.root.path().join("offline-source.json")).unwrap();
    }
}

fn decisions(view: &Value, answer: impl Fn(&Value) -> String) -> Answers {
    view["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["key"].as_str().unwrap().to_owned(), answer(item)))
        .collect()
}

#[test]
fn manifestless_arsenal_include_keeps_source_directory_coordinates() {
    let fixture = common::workspace_temp();
    let mods = fixture.path().join("mods");
    let data = fixture.path().join("hd2a_data.json");
    let library = fixture.path().join("DiveCrateData");
    let patch_name = "9ba626afa44a3aa3.patch_0";
    let folded = mods.join("Folded");
    let valid_patch = folded.join("Contents").join(patch_name);
    let mismatch = mods.join("Mismatch").join("Actual").join(patch_name);
    patch(&valid_patch, 11);
    patch(&mismatch, 12);
    let source = json!({
        "librarySystemVersion": 1, "setTopPriority": false,
        "modsLibrary": [
            {"uuid":"folded", "path":"Folded", "label":"Folded", "options":[
                {"name":"Main","include":["Contents"],"enabled":true}
            ]},
            {"uuid":"mismatch", "path":"Mismatch", "label":"Mismatch", "options":[
                {"name":"Main","include":["Different"],"enabled":true}
            ]}
        ],
        "modsList": {"daily":{"label":"Daily","mods":[
            {"uuid":"folded","enabled":true,"optionsConfig":[{"name":"Main","enabled":true}]},
            {"uuid":"mismatch","enabled":true,"optionsConfig":[{"name":"Main","enabled":true}]}
        ]}}
    });
    let original = serde_json::to_vec(&source).unwrap();
    fs::write(&data, &original).unwrap();
    let mut store = Store::open(&library, true).unwrap();

    let ordinary = store.scan(&folded).unwrap();
    assert_eq!(ordinary.package.groups[0].files[0].path, patch_name);
    assert!(ordinary.package.options.is_empty());
    drop(ordinary);

    let (migration, view) = preview(&store, &data, &mods, None).unwrap();
    let rows = view["profiles"][0]["rows"].as_array().unwrap();
    assert_eq!(rows[0]["status"], "copy", "{}", rows[0]["diff"]);
    assert_eq!(rows[0]["choiceSummary"], "Main");
    assert_eq!(rows[1]["status"], "missing");
    assert!(
        rows[1]["diff"]
            .as_str()
            .unwrap()
            .contains("外部配方无法验证 Include 目录")
    );
    assert_eq!(view["decisions"].as_array().unwrap().len(), 1);
    let answers = decisions(&view, |decision| {
        assert!(decision["key"].as_str().unwrap().starts_with("skip:"));
        "skip".to_owned()
    });
    commit(&mut store, migration, answers, "folded", "folded").unwrap();
    assert_eq!(store.state.works.len(), 1);
    let work = &store.state.works[0];
    let selection = work.selected.clone();
    let package = store.get(&selection.build_id).unwrap();
    assert_eq!(selection.options.groups(&package).unwrap(), vec![0]);
    let asset = &package.groups[0].files[0];
    assert_eq!(asset.path, format!("Contents/{patch_name}"));
    assert_eq!(
        fs::read(store.object(&asset.sha256).unwrap()).unwrap(),
        fs::read(valid_patch).unwrap()
    );
    assert_eq!(fs::read(&data).unwrap(), original);
}

fn prefer_daily_blue(view: &Value) -> Answers {
    decisions(view, |decision| {
        decision["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|choice| choice["label"].as_str().unwrap().contains("日常"))
            .expect("a blue daily candidate")["id"]
            .as_str()
            .unwrap()
            .to_owned()
    })
}

#[test]
fn migration_through_desktop_contract_keeps_source_and_acknowledgment_after_restart() {
    let mut app = common::Harness::new();
    let fixture = Fixture::new(false);
    let original = fs::read(&fixture.data).unwrap();
    let previous = app.state()["active"].clone();
    let data = app.grant(&fixture.data, "arsenalData");
    let mods = app.grant(&fixture.mods, "modsRoot");
    let preview = app.ok("previewMigration", json!({"dataRef":data, "modsRef":mods}));
    assert_eq!(preview["needsMapping"], true);
    let workspace_before_release = app.state();
    app.ok("release", json!({"refs":[mods]}));
    let invalidated = app.request(
        "confirmMappings",
        json!({
            "previewRef":preview["previewRef"], "digest":preview["digest"],
            "resolutions":decisions(&preview, |_| "accept".to_owned())
        }),
    );
    assert_eq!(invalidated["error"]["code"], "PREVIEW_STALE");
    assert_eq!(app.state(), workspace_before_release);
    let mods = app.grant(&fixture.mods, "modsRoot");
    let preview = app.ok("previewMigration", json!({"dataRef":data, "modsRef":mods}));
    let ready = app.ok(
        "confirmMappings",
        json!({
            "previewRef":preview["previewRef"], "digest":preview["digest"],
            "resolutions":decisions(&preview, |_| "accept".to_owned())
        }),
    );
    let input = json!({
        "previewRef":ready["previewRef"], "digest":ready["digest"],
        "resolutions":prefer_daily_blue(&ready)
    });
    let revision = app.rev;
    let receipt = app.send("commitMigration", input.clone(), "migrate-once", revision);
    assert_eq!(receipt["result"]["profiles"], 2, "{receipt}");
    assert_eq!(fs::read(&fixture.data).unwrap(), original);
    fixture.detach();
    let state = app.state();
    assert_eq!(state["active"], previous);
    let experiment = state["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "实验")
        .unwrap()["id"]
        .clone();
    let profile = json!({"profileId":experiment});
    app.ok("selectProfile", profile.clone());
    let review = app.ok("listMigrationRows", profile.clone());
    assert_eq!(review["needsReview"], true);
    assert!(
        app.ok("analyze", json!({}))["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["code"] == "MIGRATION_REVIEW")
    );
    assert_eq!(
        app.request(
            "reviewMigration",
            json!({"profileId":experiment,"digest":"old"})
        )["error"]["code"],
        "PREVIEW_STALE"
    );
    app.ok(
        "reviewMigration",
        json!({"profileId":experiment,"digest":review["reviewDigest"]}),
    );
    app.reopen();
    let replay = app.send("commitMigration", input, "migrate-once", revision);
    assert_eq!(replay["result"], receipt["result"]);
    assert_eq!(app.state()["profiles"].as_array().unwrap().len(), 3);
    let saved = app.ok("listMigrationRows", profile.clone());
    assert_eq!(saved["needsReview"], false);
    assert_eq!(saved["rows"], review["rows"]);
    assert!(
        !app.ok("analyze", json!({}))["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["code"] == "MIGRATION_REVIEW")
    );
    let copied = app.ok(
        "createProfile",
        json!({"name":"实验副本","copyFromId":experiment}),
    );
    let copied = app.ok(
        "listMigrationRows",
        json!({"profileId":copied["profileId"]}),
    );
    assert_eq!(copied["receiptId"], saved["receiptId"]);
    assert_eq!(copied["rows"], saved["rows"]);
    assert_eq!(copied["needsReview"], true);
    assert_eq!(app.ok("listMigrationRows", profile)["needsReview"], false);
}

#[test]
fn adoption_uses_last_deployed_source_while_editing_a_different_profile() {
    let fixture = Fixture::new(false);
    let original = json!({
        "librarySystemVersion":1, "setTopPriority":false,
        "selectedProfile":"separate", "deployedProfile":"original",
        "modsLibrary":[{"uuid":"audio","label":"Audio","path":"Audio"}],
        "modsList":{
            "original":{"label":"Arsenal Original","mods":[{"uuid":"audio","enabled":true}]},
            "separate":{"label":"Arsenal Current","mods":[{"uuid":"audio","enabled":false}]}
        }
    });
    fixture.write(&original);
    let mut app = common::Harness::new();
    let original_active = app.state()["active"].clone();
    let source = app.grant(&fixture.data, "arsenalData");
    let mods = app.grant(&fixture.mods, "modsRoot");
    let preview_source = |app: &mut common::Harness| {
        let inventory = app.ok("inspectMigration", json!({"dataRef":source}));
        app.ok("previewMigration", json!({
            "inventoryRef":inventory["previewRef"],"inventoryDigest":inventory["digest"],"modsRef":mods,
            "profileKeys":["original"]
        }))
    };
    let migration = preview_source(&mut app);
    assert_eq!(migration["needsMapping"], false);
    app.ok(
        "commitMigration",
        json!({
            "previewRef":migration["previewRef"],"digest":migration["digest"],"resolutions":{}
        }),
    );
    let profile = app.state()["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "Arsenal Original")
        .unwrap()["id"]
        .clone();
    assert_eq!(app.state()["active"], original_active);

    let steamapps = app.base.join("steam/steamapps");
    let game = steamapps.join("common/Helldivers 2");
    fs::create_dir_all(game.join("bin")).unwrap();
    fs::create_dir_all(game.join("data")).unwrap();
    fs::write(
        steamapps.join("appmanifest_553850.acf"),
        r#""AppState" { "appid" "553850" "installdir" "Helldivers 2" }"#,
    )
    .unwrap();
    fs::write(game.join("bin/helldivers2.exe"), b"MZ synthetic").unwrap();
    fs::write(game.join("data/bundles.nxa"), b"index").unwrap();
    fs::write(game.join("data/bundles.00.nxa"), b"segment").unwrap();
    let name = "9ba626afa44a3aa3.patch_0";
    let patch = game.join("data").join(name);
    fs::copy(fixture.mods.join("Audio").join(name), &patch).unwrap();
    let bytes = fs::read(&patch).unwrap();
    let file_id = fsx::file_id(&fs::File::open(&patch).unwrap()).unwrap();
    let target = app.grant(&game, "gameRoot");
    let checked = app.ok("inspectGameTarget", json!({"gameRootRef":target}));
    app.ok(
        "bindGameTarget",
        json!({"gameRootRef":target,"digest":checked["digest"]}),
    );
    let adoption_preview = |app: &mut common::Harness| {
        let migration = preview_source(app);
        app.ok("previewArsenalAdoption", json!({
            "migrationPreviewRef":migration["previewRef"],"migrationDigest":migration["digest"],"profileId":profile
        }))
    };
    let p = adoption_preview(&mut app);
    assert_eq!(p["files"], 1);
    assert_eq!(app.state()["gameTarget"]["adopted"], false);
    app.ok("release", json!({"refs":[p["previewRef"]]}));
    assert!(!game.join(".divecrate-deploy").exists());
    for (field, invalid) in [
        ("deployed", json!(false)),
        ("deployed", Value::Null),
        ("deployed", json!("true")),
        ("deployedProfile", json!("missing")),
    ] {
        let mut conflicting = original.clone();
        conflicting[field] = invalid;
        fixture.write(&conflicting);
        let migration = preview_source(&mut app);
        assert_eq!(migration["needsMapping"], false);
        let refuse = app.request("previewArsenalAdoption", json!({
            "migrationPreviewRef":migration["previewRef"],"migrationDigest":migration["digest"],"profileId":profile
        }));
        assert!(
            refuse["error"]["message"]
                .as_str()
                .unwrap()
                .contains("没有上次部署记录"),
            "{refuse}"
        );
        assert!(!game.join(".divecrate-deploy").exists());
    }
    fixture.write(&original);
    let p = adoption_preview(&mut app);
    let commit = json!({"previewRef":p["previewRef"],"digest":p["digest"]});
    let revision = app.rev;
    let receipt = app.send(
        "commitArsenalAdoption",
        commit.clone(),
        "arsenal-adopt",
        revision,
    );
    assert_eq!(receipt["result"]["adopted"], true, "{receipt}");
    app.reopen();
    let repeated = app.send("commitArsenalAdoption", commit, "arsenal-adopt", revision);
    assert_eq!(repeated["result"], receipt["result"]);
    assert_eq!(
        fsx::file_id(&fs::File::open(&patch).unwrap()).unwrap(),
        file_id
    );
    assert_eq!(fs::read(&patch).unwrap(), bytes);
    assert_eq!(app.state()["active"], original_active);
    assert_eq!(app.state()["gameTarget"]["adopted"], true);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&fixture.data).unwrap()).unwrap(),
        original
    );
}

#[test]
fn shared_choice_requires_a_retained_row_and_keeps_other_sources_of_the_same_value() {
    let fixture = Fixture::new(false);
    let mut store = fixture.store();
    let mut document = fixture.document(false);
    let alternative = json!({
        "uuid":"hud","enabled":true,
        "optionsConfig":[{"name":"光效","enabled":true,"selected":0}]
    });
    document["modsList"]["daily"]["mods"]
        .as_array_mut()
        .unwrap()
        .push(alternative.clone());
    document["modsList"]["test"]["mods"][1] = alternative;
    fixture.write(&document);

    let (migration, view) = fixture.ready(&store);
    let answer = |view: &Value, shared: &str| {
        decisions(view, |decision| {
            let key = decision["key"].as_str().unwrap();
            if key.starts_with("duplicate:") {
                return "r0:0".to_owned();
            }
            assert!(key.starts_with("shared:"));
            let candidates = decision["choices"].as_array().unwrap();
            assert!(candidates.iter().any(|item| item["id"] == "r0:2"));
            assert!(candidates.iter().any(|item| item["id"] == "r1:1"));
            shared.to_owned()
        })
    };
    let before = serde_json::to_value(&store.state).unwrap();
    let rejected = commit(
        &mut store,
        migration,
        answer(&view, "r0:2"),
        "skipped-source",
        "skipped-source",
    )
    .unwrap_err();
    assert!(rejected.to_string().contains("ARSENAL_DECISIONS"));
    assert!(rejected.to_string().contains("已跳过"));
    assert_eq!(serde_json::to_value(&store.state).unwrap(), before);
    assert_eq!(fs::read_dir(store.root.join("objects")).unwrap().count(), 0);
    assert!(
        store
            .replay("skipped-source", "skipped-source")
            .unwrap()
            .is_none()
    );

    let (migration, view) = fixture.ready(&store);
    commit(
        &mut store,
        migration,
        answer(&view, "r1:1"),
        "retained-same-value",
        "retained-same-value",
    )
    .unwrap();
    let hud = store
        .state
        .works
        .iter()
        .find(|work| work.name == "HUD")
        .unwrap();
    assert_eq!(hud.selected.options.children.get(&1), Some(&1));
    let daily = review(&store, &store.state.profiles[1].id).unwrap();
    let daily = daily["rows"].as_array().unwrap();
    assert_eq!(
        daily.iter().find(|row| row["key"] == "r0:2").unwrap()["status"],
        "skipped"
    );
    let experiment = review(&store, &store.state.profiles[2].id).unwrap();
    let experiment = experiment["rows"].as_array().unwrap();
    let retained = experiment.iter().find(|row| row["key"] == "r1:1").unwrap();
    assert_eq!(retained["diff"], "");
    assert!(
        retained["choiceSummary"]
            .as_str()
            .unwrap()
            .contains("启用 金")
    );
}

fn preview_selected(
    app: &mut common::Harness,
    inventory: &Value,
    mods_ref: &str,
    keys: &[&str],
) -> Value {
    app.request(
        "previewMigration",
        json!({
            "inventoryRef":inventory["previewRef"], "inventoryDigest":inventory["digest"],
            "modsRef":mods_ref, "profileKeys":keys
        }),
    )
}

#[test]
fn selected_migration_copies_only_its_mods_and_keeps_metadata_after_source_changes() {
    let mut app = common::Harness::new();
    let fixture = Fixture::new(false);
    let mut doc = fixture.document(false);
    doc["userModsDir"] = json!(fixture.mods);
    doc["selectedProfile"] = json!("test");
    doc["deployedProfile"] = json!("daily");
    doc["modsLibrary"][0]["path"] = json!("HUD");
    doc["modsLibrary"][1]["path"] = json!("Audio");
    doc["modsLibrary"][0]["tags"] = json!(["测试标签", "作者"]);
    doc["modsLibrary"][0]["nexusData"] = json!({
        "modId":112, "fileId":"225", "version":"1.2", "updateTimestamp":1745,
        "downloadUrl":"private-download", "token":"private-token"
    });
    doc["modsList"]["daily"]["mods"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    doc["modsList"]["daily"]["mods"][0]["tags"] = json!(["我的预设"]);
    doc["modsList"]["daily"]["mods"][0]["nexusData"] = json!({"version":"1.2.4"});
    doc["modsList"]["daily"]["mods"][0]["optionsConfig"] = json!([{
        "name":"光效","enabled":true,"suboptions":[{"name":"金","enabled":false},{"name":"蓝","enabled":true}]
    }]);
    doc["modsList"]["test"]["mods"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    fixture.write(&doc);
    fs::write(
        fixture.mods.join("Audio/9ba626afa44a3aa3.patch_0"),
        b"malformed unchosen patch",
    )
    .unwrap();
    let config = fs::read(&fixture.data).unwrap();
    let data_ref = app.grant(&fixture.data, "arsenalData");
    let inventory = app.ok("inspectMigration", json!({"dataRef":data_ref}));
    assert_eq!(inventory["selectedProfile"], "test");
    assert_eq!(inventory["deployedProfile"], "daily");
    assert_eq!(
        inventory["suggestedModsRoot"],
        fsx::display(&fsx::directory(&fixture.mods).unwrap())
    );
    assert_eq!(inventory["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(inventory["profiles"][0]["modCount"], 1);
    assert_eq!(fs::read_dir(app.data.join("staging")).unwrap().count(), 0);
    let mods_ref = app.grant(&fixture.mods, "modsRoot");
    for keys in [&[][..], &["unknown"][..], &["daily", "daily"][..]] {
        let rejected = preview_selected(&mut app, &inventory, &mods_ref, keys);
        assert_eq!(rejected["error"]["code"], "ARSENAL_PROFILES", "{rejected}");
    }
    let response = preview_selected(&mut app, &inventory, &mods_ref, &["daily"]);
    assert!(response["error"].is_null(), "{response}");
    let preview = &response["result"];
    assert_eq!(preview["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(preview["profiles"][0]["key"], "daily");
    assert_eq!(preview["decisions"], json!([]));
    assert!(
        preview["profiles"][0]["rows"][0]["choiceSummary"]
            .as_str()
            .unwrap()
            .contains("启用 蓝")
    );
    let imported = app.ok(
        "commitMigration",
        json!({
            "previewRef":preview["previewRef"], "digest":preview["digest"], "resolutions":{}
        }),
    );
    assert_eq!(imported["profiles"], 1);
    assert_eq!(fs::read(&fixture.data).unwrap(), config);
    let original = fixture.mods.join("HUD/Core/9ba626afa44a3aa3.patch_0");
    let content = fsx::hash_file(&original, 152).unwrap();
    let object = app.data.join("objects").join(&content);
    let identity = |path| fsx::file_id(&fsx::plain(path, true).unwrap()).unwrap();
    assert_ne!(identity(&original), identity(&object));
    fs::write(&original, b"source externally changed after migration").unwrap();
    fixture.detach();
    app.reopen();
    let state = app.state();
    let mods = state["mods"].as_array().unwrap();
    assert_eq!(mods.len(), 1);
    assert_eq!(mods[0]["name"], "HUD");
    let recorded = &mods[0]["builds"][0]["arsenalSources"][0];
    assert_eq!(
        recorded["nexusData"],
        json!({"modId":112,"fileId":"225","version":"1.2.4","updateTimestamp":1745})
    );
    assert_eq!(recorded["tags"], json!(["作者", "我的预设", "测试标签"]));
    let profile_id = &state["profiles"][1]["id"];
    let rows = app.ok("listMigrationRows", json!({"profileId":profile_id}));
    assert_eq!(
        rows["rows"][0]["sourceMetadata"]["nexusData"],
        recorded["nexusData"]
    );
    assert!(!rows.to_string().contains("private-download"));
    assert!(!state.to_string().contains("private-token"));
    assert_eq!(fsx::hash_file(&object, 152).unwrap(), content);
    assert_eq!(app.ok("verifyLibrary", json!({}))["broken"], json!([]));
}

#[test]
fn inventory_binding_and_empty_profile_subsets_are_independent() {
    let mut app = common::Harness::new();
    let fixture = Fixture::new(false);
    let mut doc = json!({
        "setTopPriority":false,"profileOrder":["a","b"],
        "selectedProfile":"a","deployedProfile":"missing","userModsDir":"//remote.invalid/share/mods",
        "modsList":{"a":{"label":"空甲","mods":[]},"b":{"label":"空乙","mods":[]}}
    });
    fixture.write(&doc);
    let data_ref = app.grant(&fixture.data, "arsenalData");
    let mods_ref = app.grant(&fixture.mods, "modsRoot");
    let inspect =
        |app: &mut common::Harness| app.ok("inspectMigration", json!({"dataRef":data_ref}));
    let stale = inspect(&mut app);
    assert!(stale["suggestedModsRoot"].is_null());
    assert!(stale["deployedProfile"].is_null());
    assert_eq!(stale["selectedProfile"], "a");
    doc["selectedProfile"] = json!("b");
    fixture.write(&doc);
    let rejected = preview_selected(&mut app, &stale, &mods_ref, &["a"]);
    assert_eq!(rejected["error"]["code"], "ARSENAL_SOURCE_CHANGED");
    assert_eq!(app.state()["profiles"].as_array().unwrap().len(), 1);
    let run = |app: &mut common::Harness, keys: &[&str]| {
        let inventory = inspect(app);
        let response = preview_selected(app, &inventory, &mods_ref, keys);
        assert!(response["error"].is_null(), "{response}");
        let preview = &response["result"];
        app.ok(
            "commitMigration",
            json!({
                "previewRef":preview["previewRef"], "digest":preview["digest"], "resolutions":{}
            }),
        )
    };
    let a = run(&mut app, &["a"]);
    let b = run(&mut app, &["b"]);
    assert_ne!(a["receiptId"], b["receiptId"]);
    let again = run(&mut app, &["a"]);
    assert_eq!(again["replay"], true);
    assert_eq!(again["receiptId"], a["receiptId"]);
    let whole = run(&mut app, &["b", "a"]);
    let old_api = app.ok(
        "previewMigration",
        json!({"dataRef":data_ref,"modsRef":mods_ref}),
    );
    assert_eq!(old_api["replay"], true);
    assert_eq!(old_api["receiptId"], whole["receiptId"]);
    assert_eq!(app.state()["profiles"].as_array().unwrap().len(), 5);
    use sha2::{Digest, Sha256};
    let legacy_source_hash = hex::encode(Sha256::digest(fs::read(&fixture.data).unwrap()));
    let expected_legacy = divecrate::model::digest(&(
        1,
        legacy_source_hash,
        false,
        Answers::new(),
        Vec::<String>::new(),
        Vec::<String>::new(),
    ))
    .unwrap();
    let db = rusqlite::Connection::open_with_flags(
        app.data.join("DiveCrate.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let actual: String = db
        .query_row(
            "SELECT fingerprint FROM migrations WHERE id=?1",
            [whole["receiptId"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(actual, expected_legacy);
}

#[test]
fn unselected_bad_names_rows_and_library_options_do_not_block_valid_profiles() {
    let mut app = common::Harness::new();
    let fixture = Fixture::new(false);
    let mut doc = fixture.document(false);
    doc["modsLibrary"][0]["path"] = json!("HUD");
    doc["modsLibrary"][1]["path"] = json!("Audio");
    doc["modsLibrary"][1]["options"] = json!([{"enabled":true}]);
    doc["modsList"]["daily"]["mods"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    doc["modsList"]["test"]["mods"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    doc["modsList"]["long"] = json!({"label":"甲".repeat(81),"mods":[]});
    doc["modsList"]["bad-row"] = json!({"label":"坏行","mods":[
        {"uuid":"hud","enabled":true,"optionsConfig":[{"enabled":true}]}
    ]});
    fixture.write(&doc);
    let data_ref = app.grant(&fixture.data, "arsenalData");
    let mods_ref = app.grant(&fixture.mods, "modsRoot");
    let inventory = app.ok("inspectMigration", json!({"dataRef":data_ref}));
    let profile = inventory["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == "long")
        .unwrap();
    assert_eq!(profile["issue"], "名称不符合迁入要求");
    for (key, code, detail) in [
        ("long", "ARSENAL_PROFILE", "名称无效"),
        ("bad-row", "ARSENAL_ROW", "「坏行」第 1 行"),
        ("test", "ARSENAL_ROW", "「实验」第 1 行引用的共享库"),
    ] {
        let rejected = preview_selected(&mut app, &inventory, &mods_ref, &[key]);
        assert_eq!(rejected["error"]["code"], code, "{rejected}");
        assert!(
            rejected["error"]["message"]
                .as_str()
                .unwrap()
                .contains(detail),
            "{rejected}"
        );
    }
    assert_eq!(fs::read_dir(app.data.join("staging")).unwrap().count(), 0);
    let response = preview_selected(&mut app, &inventory, &mods_ref, &["daily"]);
    assert!(response["error"].is_null(), "{response}");
    let preview = &response["result"];
    assert_eq!(preview["profiles"][0]["name"], "日常");
    let import = app.ok(
        "commitMigration",
        json!({
            "previewRef":preview["previewRef"],"digest":preview["digest"],"resolutions":{}
        }),
    );
    assert_eq!(import["profiles"], 1);
    assert_eq!(app.state()["mods"].as_array().unwrap().len(), 1);
    doc["modsLibrary"][1]["uuid"] = json!("hud");
    fixture.write(&doc);
    assert_eq!(
        app.request("inspectMigration", json!({"dataRef":data_ref}))["error"]["code"],
        "ARSENAL_DUPLICATE_ID"
    );
}

#[test]
fn profile_hints_accept_old_source_types_and_never_match_an_empty_key() {
    let mut app = common::Harness::new();
    let fixture = Fixture::new(false);
    let data_ref = app.grant(&fixture.data, "arsenalData");
    let mods_ref = app.grant(&fixture.mods, "modsRoot");
    let mut doc = json!({"setTopPriority":false,
        "modsList":{"":{"label":"无键预设","mods":[]},"a":{"label":"正常预设","mods":[]}}
    });
    for (prior, current) in [
        (json!(false), json!("")),
        (json!("missing"), json!(1)),
        (json!(""), json!({})),
    ] {
        doc["deployedProfile"] = prior;
        doc["selectedProfile"] = current;
        fixture.write(&doc);
        let inventory = app.ok("inspectMigration", json!({"dataRef":data_ref}));
        assert_eq!(inventory["profiles"].as_array().unwrap().len(), 2);
        assert!(inventory["selectedProfile"].is_null());
        assert!(inventory["deployedProfile"].is_null());
        let old_api = app.ok(
            "previewMigration",
            json!({"dataRef":data_ref,"modsRef":mods_ref}),
        );
        assert_eq!(old_api["profiles"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn arsenal_still_blocks_local_game_root_and_game_package() {
    let mut app = common::Harness::new();
    let fixture = Fixture::new(false);
    let mut doc = fixture.document(false);
    doc["modsLibrary"][0]["path"] = json!("HUD");
    doc["modsList"]["daily"]["mods"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    fixture.write(&doc);
    let data_ref = app.grant(&fixture.data, "arsenalData");
    let mods_ref = app.grant(&fixture.mods, "modsRoot");
    let inventory = app.ok("inspectMigration", json!({"dataRef":data_ref}));
    let marker = fixture.mods.join("bin/helldivers2.exe");
    fs::create_dir(marker.parent().unwrap()).unwrap();
    fs::write(&marker, b"synthetic ordinary game root marker").unwrap();
    let rejected = preview_selected(&mut app, &inventory, &mods_ref, &["daily"]);
    assert_eq!(rejected["error"]["code"], "ARSENAL_ROOT");
    fs::remove_file(marker).unwrap();
    fs::write(
        fixture.mods.join("HUD/helldivers2.exe"),
        b"synthetic package marker",
    )
    .unwrap();
    let result = preview_selected(&mut app, &inventory, &mods_ref, &["daily"]);
    assert!(result["error"].is_null(), "{result}");
    assert_eq!(
        result["result"]["profiles"][0]["rows"][0]["status"],
        "missing"
    );
    assert_eq!(fs::read_dir(app.data.join("staging")).unwrap().count(), 0);
}

#[test]
fn c01_precedence_sort_direction_and_selected_children_are_preserved() {
    for top in [true, false] {
        let fixture = Fixture::new(top);
        let mut store = fixture.store();
        let active = store.state.active.clone();
        let (migration, view) = fixture.ready(&store);
        assert_eq!(view["selectedSourceProfile"], "daily");
        assert!(
            view["profiles"][0]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["choiceSummary"].as_str().unwrap().contains("启用 蓝"))
        );
        assert!(
            view["profiles"][1]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["choiceSummary"]
                    .as_str()
                    .unwrap()
                    .contains("关闭，记住 金"))
        );
        assert_eq!(view["decisions"].as_array().unwrap().len(), 1);
        let result = commit(
            &mut store,
            migration,
            prefer_daily_blue(&view),
            "copy-c01",
            "intent-c01",
        )
        .unwrap();
        assert_eq!(result["profiles"], 2);
        assert_eq!(result["partial"], true);
        assert_eq!(store.state.active, active);
        assert_eq!(store.state.works.len(), 2);
        let hud = store
            .state
            .works
            .iter()
            .find(|work| work.name == "HUD")
            .unwrap();
        let audio = store
            .state
            .works
            .iter()
            .find(|work| work.name == "Audio")
            .unwrap();
        assert_eq!(hud.selected.options.children.get(&1), Some(&0));
        let daily = &store.state.profiles[1];
        let experiment = &store.state.profiles[2];
        let summarize = |members: &[divecrate::model::Member]| -> Vec<(String, bool)> {
            members
                .iter()
                .map(|m| (m.mod_id.clone(), m.enabled))
                .collect()
        };
        let mut daily_order = vec![(hud.id.clone(), true), (audio.id.clone(), false)];
        let mut test_order = vec![(audio.id.clone(), true), (hud.id.clone(), true)];
        if top {
            daily_order.reverse();
            test_order.reverse();
        }
        assert_eq!(summarize(&daily.members), daily_order);
        assert_eq!(summarize(&experiment.members), test_order);
        assert!(!needs_review(&store, &daily.id).unwrap());
        assert!(needs_review(&store, &experiment.id).unwrap());
        let experiment_view = review(&store, &experiment.id).unwrap();
        assert!(
            !experiment_view
                .to_string()
                .contains("test-only-excluded-token")
        );
        assert!(experiment_view.to_string().contains("关闭，记住 金"));
    }
}

#[test]
fn c02_reports_ambiguous_or_invalid_row_and_rejects_silent_commit() {
    for invalid in ["out-of-range", "duplicate-name", "wrong-directory"] {
        let fixture = Fixture::new(false);
        let mut store = fixture.store();
        let mut document = fixture.document(false);
        let row = &mut document["modsList"]["daily"]["mods"][0]["optionsConfig"];
        match invalid {
            "out-of-range" => row[0]["selected"] = json!(7),
            "duplicate-name" => {
                *row = json!([{"name":"光效","enabled":true},{"name":"光效","enabled":false}])
            }
            _ => row[0]["include"] = json!(["Gold"]),
        }
        fixture.write(&document);
        let (migration, view) = fixture.ready(&store);
        let affected = &view["profiles"][0]["rows"][0];
        assert_eq!(affected["status"], "missing");
        assert!(affected["diff"].as_str().unwrap().contains("第 1 行"));
        assert!(
            commit(
                &mut store,
                migration,
                Answers::new(),
                "bad-choice",
                "bad-choice"
            )
            .is_err()
        );
        assert_eq!(store.state.profiles.len(), 1);
        assert!(store.state.works.is_empty());
    }
}

#[test]
fn c03_absolute_mapping_is_explicit_and_missing_or_escaping_rows_are_partial() {
    let fixture = Fixture::new(false);
    let mut store = fixture.store();
    let outside = fixture.root.path().join("private-settings-example");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("manifest.json"), b"fixture-private-marker").unwrap();
    let mut document = fixture.document(false);
    document["modsLibrary"][1]["path"] = json!("../private-settings-example");
    fixture.write(&document);
    let (mut migration, pending) = preview(&store, &fixture.data, &fixture.mods, None).unwrap();
    assert_eq!(pending["needsMapping"], true);
    assert_eq!(pending["decisions"].as_array().unwrap().len(), 1);
    assert!(!pending.to_string().contains("C:\\Mods"));
    assert!(confirm_mappings(&store, &mut migration, &Answers::new()).is_err());
    let view = confirm_mappings(
        &store,
        &mut migration,
        &decisions(&pending, |_| "accept".to_owned()),
    )
    .unwrap();
    assert_eq!(view["profiles"][0]["rows"][1]["status"], "missing");
    let choices = decisions(&view, |decision| {
        if decision["key"].as_str().unwrap().starts_with("skip:") {
            "skip".to_owned()
        } else {
            prefer_daily_blue(&json!({"decisions":[decision]}))
                .into_values()
                .next()
                .unwrap()
        }
    });
    let result = commit(&mut store, migration, choices, "partial", "partial").unwrap();
    assert_eq!(result["partial"], true);
    assert!(
        store.state.profiles[1..]
            .iter()
            .all(|p| needs_review(&store, &p.id).unwrap())
    );
    assert_eq!(
        fs::read(outside.join("manifest.json")).unwrap(),
        b"fixture-private-marker"
    );
}

#[test]
fn c04_source_changes_do_not_commit_and_valid_receipts_survive_detachment() {
    let fixture = Fixture::new(true);
    let mut store = fixture.store();
    let (migration, view) = fixture.ready(&store);
    let changed = fixture.mods.join("HUD/Blue/9ba626afa44a3aa3.patch_0");
    patch(&changed, 80);
    let error = commit(
        &mut store,
        migration,
        prefer_daily_blue(&view),
        "changed-package",
        "changed-package",
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("ARSENAL_SOURCE_CHANGED"));
    assert_eq!(store.state.profiles.len(), 1);
    assert!(store.state.works.is_empty());
    let (migration, view) = fixture.ready(&store);
    let mut document = fixture.document(true);
    document["selectedProfile"] = json!("test");
    fixture.write(&document);
    assert!(
        commit(
            &mut store,
            migration,
            prefer_daily_blue(&view),
            "changed-config",
            "changed-config"
        )
        .is_err()
    );
    assert_eq!(store.state.profiles.len(), 1);
    let (migration, view) = fixture.ready(&store);
    commit(
        &mut store,
        migration,
        prefer_daily_blue(&view),
        "valid",
        "valid",
    )
    .unwrap();
    let experiment = store.state.profiles[2].id.clone();
    drop(store);
    fixture.detach();
    let reopened = Store::open(&fixture.library, false).unwrap();
    assert!(needs_review(&reopened, &experiment).unwrap());
    assert_eq!(
        review(&reopened, &experiment).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(reopened.verify_all().unwrap()["broken"], json!([]));
}

#[test]
fn c05_c11_replay_and_existing_shared_choice_preserve_source_and_new_edits() {
    let fixture = Fixture::new(true);
    let mut store = fixture.store();
    let original = fs::read(&fixture.data).unwrap();
    let original_manifest = fs::read(fixture.mods.join("HUD/manifest.json")).unwrap();
    let mut state = store.state.clone();
    let chosen_profile = state.add("日常", None).unwrap();
    state.active.clone_from(&chosen_profile);
    let hud = store.scan(&fixture.mods.join("HUD")).unwrap();
    let third = Options::default();
    let mut builds = Vec::new();
    let (mid, _, _) = insert_scan(&mut state, &store, &mut builds, &hud, &third, false).unwrap();
    store.materialize(&[&hud]).unwrap();
    store
        .save(Save {
            key: "seed",
            intent: "seed",
            state,
            result: json!(true),
            builds,
            migration: None,
            remove_builds: Vec::new(),
        })
        .unwrap();
    let (migration, view) = fixture.ready(&store);
    assert_eq!(view["decisions"], json!([]));
    let result = commit(
        &mut store,
        migration,
        Answers::new(),
        "initial-copy",
        "initial-copy",
    )
    .unwrap();
    assert_eq!(result["profiles"], 2);
    assert_eq!(store.state.active, chosen_profile);
    assert_eq!(store.state.profiles[2].name, "日常（Arsenal 2）");
    assert_eq!(store.state.work(&mid).unwrap().selected.options, third);
    let receipt = result["receiptId"].clone();
    let (migration, view) = fixture.ready(&store);
    assert_eq!(view["replay"], true);
    assert_eq!(
        commit(
            &mut store,
            migration,
            Answers::new(),
            "initial-copy",
            "initial-copy"
        )
        .unwrap(),
        result
    );
    let mut state = store.state.clone();
    state
        .work_mut(&mid)
        .unwrap()
        .selected
        .options
        .enabled
        .insert(0);
    store
        .save(Save {
            key: "explicit-choice",
            intent: "explicit-choice",
            state,
            result: json!(true),
            builds: Vec::new(),
            migration: None,
            remove_builds: Vec::new(),
        })
        .unwrap();
    let (migration, view) = fixture.ready(&store);
    assert_eq!(view["replay"], true);
    assert_eq!(view["decisions"], json!([]));
    let replay = commit(
        &mut store,
        migration,
        Answers::new(),
        "new-copy-key",
        "new-copy-key",
    )
    .unwrap();
    assert_eq!(replay["receiptId"], receipt);
    assert_eq!(replay["replay"], true);
    assert_eq!(store.state.profiles.len(), 4);
    assert!(
        store
            .state
            .work(&mid)
            .unwrap()
            .selected
            .options
            .enabled
            .contains(&0)
    );
    assert_eq!(fs::read(&fixture.data).unwrap(), original);
    assert_eq!(
        fs::read(fixture.mods.join("HUD/manifest.json")).unwrap(),
        original_manifest
    );
    let tracked = store
        .state
        .profiles
        .iter()
        .find(|profile| profile.name == "日常（Arsenal 2）")
        .unwrap()
        .id
        .clone();
    let review_hud = |store: &Store| {
        review(store, &tracked).unwrap()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["modId"] == mid)
            .unwrap()["matchingSourceChoices"]
            .clone()
    };
    assert!(review_hud(&store)["enabled"].is_array());
    let alternate = fixture.root.path().join("different-hud-version");
    package(
        &alternate,
        "HUD newer",
        "72bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        88,
    );
    let scan = store.scan(&alternate).unwrap();
    let mut state = store.state.clone();
    let mut builds = Vec::new();
    let (same_mod, version, _) = insert_scan(
        &mut state,
        &store,
        &mut builds,
        &scan,
        &Options::default(),
        false,
    )
    .unwrap();
    assert_eq!(same_mod, mid);
    state.work_mut(&mid).unwrap().selected = divecrate::model::Selection {
        build_id: version,
        options: Options::default(),
    };
    store.materialize(&[&scan]).unwrap();
    store
        .save(Save {
            key: "different-version",
            intent: "different-version",
            state,
            result: json!(true),
            builds,
            migration: None,
            remove_builds: Vec::new(),
        })
        .unwrap();
    assert!(review_hud(&store).is_null());
}

#[test]
fn c08_loader_candidates_do_not_become_members_or_replace_current_global() {
    let fixture = Fixture::new(false);
    let mut store = fixture.store();
    let mut state = store.state.clone();
    let mut sources = Vec::new();
    let mut builds = Vec::new();
    for (name, number, guid) in [
        ("LoaderA", 30, "21b572a5-ee63-460f-981a-0caa17f2f844"),
        ("LoaderB", 31, "714eca29-fbe9-45f0-abd9-eacea7100dd0"),
    ] {
        package(&fixture.mods.join(name), name, guid, number);
        sources.push(store.scan(&fixture.mods.join(name)).unwrap());
    }
    // Synthetic catalogue entries stand in for exact builds already classified by the trusted rule.
    let mut mod_ids = Vec::new();
    for scan in &sources {
        let (mid, _, _) = insert_scan(
            &mut state,
            &store,
            &mut builds,
            scan,
            &Options::default(),
            false,
        )
        .unwrap();
        state.work_mut(&mid).unwrap().loader = true;
        mod_ids.push(mid);
    }
    state.loader = Some(mod_ids[1].clone());
    store
        .materialize(&sources.iter().collect::<Vec<_>>())
        .unwrap();
    store
        .save(Save {
            key: "known-loaders",
            intent: "known-loaders",
            state,
            result: json!(true),
            builds,
            migration: None,
            remove_builds: Vec::new(),
        })
        .unwrap();
    let doc = json!({"setTopPriority":false,"modsList":{
        "alpha":{"label":"甲","mods":[{"path":"LoaderA","enabled":true},{"path":"LoaderB","enabled":false}]},
        "beta":{"label":"乙","mods":[{"path":"LoaderB","enabled":true}]}
    }});
    fixture.write(&doc);
    let (migration, view) = preview(&store, &fixture.data, &fixture.mods, None).unwrap();
    assert_eq!(view["decisions"], json!([]));
    commit(
        &mut store,
        migration,
        Answers::new(),
        "import-loaders",
        "import-loaders",
    )
    .unwrap();
    let alpha = store.state.profiles[1].id.clone();
    assert_eq!(store.state.loader.as_ref(), Some(&mod_ids[1]));
    assert!(store.state.profiles[1].members.is_empty());
    drop(store);
    fixture.detach();
    let mut store = Store::open(&fixture.library, false).unwrap();
    let history = review(&store, &alpha).unwrap();
    assert_eq!(history["rows"][0]["placement"], "loader");
    assert_eq!(history["rows"][1]["enabled"], false);
    assert_eq!(history["rows"][1]["sourceRank"], 1);
    assert!(needs_review(&store, &alpha).unwrap());

    let original_digest = review_digest(&store, &alpha).unwrap();
    let mut state = store.state.clone();
    state.active.clone_from(&alpha);
    state.current_mut().unwrap().reviewed = Some(original_digest.clone());
    store
        .save(Save {
            key: "review-alpha",
            intent: "review-alpha",
            state,
            result: json!(true),
            builds: Vec::new(),
            migration: None,
            remove_builds: Vec::new(),
        })
        .unwrap();
    assert!(!needs_review(&store, &alpha).unwrap());
    let mut state = store.state.clone();
    state.loader = Some(mod_ids[0].clone());
    store
        .save(Save {
            key: "switch-loader",
            intent: "switch-loader",
            state,
            result: json!(true),
            builds: Vec::new(),
            migration: None,
            remove_builds: Vec::new(),
        })
        .unwrap();
    // Matching the source again removes the real difference in Alpha. Beta
    // expected the previously shared loader and still needs to be reviewed.
    assert!(!needs_review(&store, &alpha).unwrap());
    assert!(needs_review(&store, &store.state.profiles[2].id).unwrap());
    assert_ne!(review_digest(&store, &alpha).unwrap(), original_digest);
}

#[test]
fn rejects_unknown_layout_duplicate_keys_and_unspecified_order() {
    let fixture = Fixture::new(true);
    let store = fixture.store();
    let mut doc = fixture.document(true);
    doc["librarySystemVersion"] = json!(21);
    fixture.write(&doc);
    let error = preview(&store, &fixture.data, &fixture.mods, None)
        .err()
        .unwrap();
    assert!(error.to_string().contains("ARSENAL_VERSION"));
    fs::write(
        &fixture.data,
        br#"{"modsList":{},"discarded":{"a":1,"a":2}}"#,
    )
    .unwrap();
    let error = preview(&store, &fixture.data, &fixture.mods, None)
        .err()
        .unwrap();
    assert!(error.to_string().contains("ARSENAL_JSON"));
    let mut doc = fixture.document(true);
    doc.as_object_mut().unwrap().remove("setTopPriority");
    fixture.write(&doc);
    let error = preview(&store, &fixture.data, &fixture.mods, None)
        .err()
        .unwrap();
    assert!(error.to_string().contains("ORDER_REQUIRED"));
    assert!(preview(&store, &fixture.data, &fixture.mods, Some(true)).is_ok());
}
