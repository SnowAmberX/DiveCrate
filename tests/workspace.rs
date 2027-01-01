mod common;

use common::{Harness, workspace_temp};
use divecrate::{api::Session, model::id};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

impl Harness {
    fn commit(&mut self, m: &str, p: &Value) -> Value {
        self.ok(m, token(p))
    }
    fn scan(&mut self, path: &Path) -> Value {
        let r = self.grant(path, "package");
        self.ok("scanSources", json!({"sourceRef":r}))
    }
    fn preview(&mut self, sc: &Value, enabled: bool, items: &[usize]) -> Value {
        self.ok("previewImport",json!({"scanRef":sc["scanRef"],"choice":{"options":{"enabled":items,"children":{}},"enable":enabled,"independent":false}}))
    }
    fn add(&mut self, path: &Path, enabled: bool, items: &[usize]) -> Value {
        let scan = self.scan(path);
        let preview = self.preview(&scan, enabled, items);
        self.commit("commitImport", &preview)
    }
    fn edits(&mut self, edits: Value) {
        let pid = self.state()["active"].clone();
        let p = self.ok("previewEdits", json!({"profileId":pid,"edits":edits}));
        self.commit("commitEdits", &p);
    }
    fn plan(&mut self, name: &str) -> Value {
        let r = self.grant(&self.base.join("out"), "exportParent");
        self.ok("makePlan", json!({"name":name,"exportParentRef":r}))
    }
}
fn token(v: &Value) -> Value {
    json!({"previewRef":v["previewRef"],"digest":v["digest"]})
}
fn patch(path: &Path, marker: u8) {
    let mut data = vec![0u8; 185];
    data[0..4].copy_from_slice(&0xf0000011u32.to_le_bytes());
    data[4..8].copy_from_slice(&1u32.to_le_bytes());
    data[8..12].copy_from_slice(&1u32.to_le_bytes());
    data[72..80].copy_from_slice(&2u64.to_le_bytes());
    data[80..84].copy_from_slice(&1u32.to_le_bytes());
    data[104..112].copy_from_slice(&1u64.to_le_bytes());
    data[112..120].copy_from_slice(&2u64.to_le_bytes());
    data[120..128].copy_from_slice(&184u64.to_le_bytes());
    data[160..164].copy_from_slice(&1u32.to_le_bytes());
    data[184] = marker;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap()
}
fn fixture(base: &Path, title: &str, guid: &str, marker: u8) -> PathBuf {
    let dir = base.join(title);
    fs::create_dir(&dir).unwrap();
    let manifest = json!({"Version":1,"Name":title,"Guid":guid,"Options":[{"Name":"准星","Include":["main"]},{"Name":"音效","Include":["audio"]}]});
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    patch(&dir.join("main/99abcdef12345678.patch_7"), marker);
    patch(&dir.join("audio/99abcdef12345678.patch_20"), marker + 1);
    dir
}

#[test]
fn manager_update_preferences_default_in_old_libraries_and_survive_reopen() {
    let mut h = Harness::new();
    assert_eq!(h.state()["checkPrerelease"], true);
    h.ok("closeSession", json!({}));
    {
        let db = rusqlite::Connection::open(h.data.join("DiveCrate.sqlite3")).unwrap();
        let body: String = db
            .query_row("SELECT body FROM workspace WHERE singleton=1", [], |row| {
                row.get(0)
            })
            .unwrap();
        let mut legacy: Value = serde_json::from_str(&body).unwrap();
        assert!(
            legacy
                .as_object_mut()
                .unwrap()
                .remove("checkPrerelease")
                .is_some()
        );
        db.execute(
            "UPDATE workspace SET body=?1 WHERE singleton=1",
            [legacy.to_string()],
        )
        .unwrap();
    }
    h.session = Session::new(&h.base.join("app")).unwrap();
    h.sid.clear();
    h.open("open");
    assert_eq!(h.state()["checkPrerelease"], true);

    let package = fixture(
        &h.base,
        "测试模组",
        "e45bee2c-0a07-4453-ad1b-3db6813266a9",
        7,
    );
    h.add(&package, true, &[0]);
    let first = h.state()["active"].clone();
    h.ok("createProfile", json!({"name":"拍照","copyFromId":first}));
    let mut expected = h.state();
    let comparison = h.ok("compareGameDeployment", json!({}));
    let rev = h.rev;
    let on = json!({"checkPrerelease":true});
    let unchanged_key = id();
    let unchanged = h.send("editUpdatePreferences", on.clone(), &unchanged_key, rev);
    assert!(unchanged["error"].is_null(), "{unchanged}");
    assert_eq!(unchanged["result"], json!({"changed":false}));
    assert_eq!(h.rev, rev);
    let off = json!({"checkPrerelease":false});
    assert_eq!(
        h.send("editUpdatePreferences", off.clone(), &unchanged_key, rev)["error"]["code"],
        "KEY_REUSED"
    );
    assert_eq!(h.rev, rev);
    let key = id();
    let saved = h.send("editUpdatePreferences", off.clone(), &key, rev);
    assert!(saved["error"].is_null(), "{saved}");
    assert_eq!(saved["result"], json!({"changed":true}));
    assert_eq!(h.rev, rev + 1);
    expected["checkPrerelease"] = json!(false);
    assert_eq!(h.state(), expected);
    assert_eq!(h.ok("compareGameDeployment", json!({})), comparison);
    h.reopen();
    assert_eq!(h.state(), expected);
    assert_eq!(
        h.send("editUpdatePreferences", on, &unchanged_key, rev)["result"],
        unchanged["result"]
    );
    assert_eq!(h.state()["checkPrerelease"], false);
    assert_eq!(
        h.send("editUpdatePreferences", off.clone(), &key, rev)["result"],
        saved["result"]
    );
    assert_eq!(h.rev, rev + 1);
    assert_eq!(
        h.send("editUpdatePreferences", off.clone(), &id(), rev)["error"]["code"],
        "STALE_REV"
    );
    assert_eq!(
        h.send(
            "editUpdatePreferences",
            json!({"checkPrerelease":true}),
            &key,
            h.rev
        )["error"]["code"],
        "KEY_REUSED"
    );
    assert_eq!(h.ok("editUpdatePreferences", off), json!({"changed":false}));
    assert_eq!(h.rev, rev + 1);
    h.ok("selectProfile", json!({"profileId":first}));
    assert_eq!(h.state()["checkPrerelease"], false);
}

#[test]
fn update_sources_are_saved_for_the_work_and_versions_are_saved_for_each_build() {
    let mut h = Harness::new();
    let guid = "e45bee2c-0a07-4453-ad1b-3db6813266a9";
    let first = fixture(&h.base, "当前包", guid, 1);
    let second = fixture(&h.base, "更新后的包", guid, 5);
    let first = h.add(&first, true, &[0]);
    let second = h.add(&second, false, &[0]);
    let save = json!({
        "modId": first["modId"], "buildId": first["buildId"],
        "github": "https://github.com/Owner/Project",
        "nexus": "https://www.nexusmods.com/helldivers2/mods/20017?tab=files",
        "version": "1.2.0",
    });
    assert_eq!(h.ok("editUpdateSource", save.clone())["changed"], true);
    let rev = h.rev;
    assert_eq!(h.ok("editUpdateSource", save.clone())["changed"], false);
    assert_eq!(h.rev, rev);
    h.reopen();
    let item = &h.state()["mods"][0];
    assert_eq!(item["update"]["github"], "Owner/Project");
    assert_eq!(item["update"]["nexus"], 20017);
    assert_eq!(item["update"]["version"], "1.2.0");
    let plan = h.ok(
        "previewModSelection",
        json!({
            "modId": first["modId"],
            "selection": {"buildId": second["buildId"],"options":{"enabled":[0],"children":{}}},
        }),
    );
    h.commit("commitModSelection", &plan);
    let item = &h.state()["mods"][0];
    assert_eq!(item["update"]["github"], "Owner/Project");
    assert!(item["update"]["version"].is_null());
    assert_eq!(
        h.request("editUpdateSource", save)["error"]["code"],
        "PREVIEW_STALE"
    );
}

#[test]
fn mdl_lookalike_warns_on_import_and_cannot_supply_hud() {
    let mut h = Harness::new();
    let candidate = fixture(
        &h.base,
        "MDL3.6 预览版 3.6.0-dev.1",
        "be5108de-20d9-4f75-bfc6-b63307c70cbe",
        1,
    );
    let preview = h.scan(&candidate);
    assert_eq!(preview["loader"], false);
    assert!(preview["loaderRelease"].is_null());
    assert!(
        preview["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| {
                warning
                    .as_str()
                    .unwrap()
                    .contains("可能是其他版本或内容已改动")
            })
    );
    let import = h.preview(&preview, true, &[0]);
    let candidate_id = h.commit("commitImport", &import)["modId"].clone();
    assert_eq!(
        h.request("previewLoader", json!({"modId":candidate_id}))["error"]["code"],
        "LOADER_UNRESOLVED"
    );

    let hud = h.base.join("SynthHUD");
    patch(&hud.join("HolographicHUD/1200000000000000.patch_0"), 2);
    patch(&hud.join("ShipLights/3400000000000000.patch_0"), 3);
    fs::write(
        hud.join("manifest.json"),
        json!({
            "Version":1,"Name":"HolographicHUD","Guid":"34ab766f-32fb-40f9-a278-f0d9f4efbe73",
            "Description":"需要 MDL3.6 和 HD2 Data Hub 0.7.5。",
            "Options":[
                {"Name":"主项","Include":["HolographicHUD"]},
                {"Name":"静态光效","Include":["ShipLights"]},
            ],
        })
        .to_string(),
    )
    .unwrap();
    let hud_import = h.add(&hud, true, &[1]);
    let plan = h.ok("analyze", json!({}));
    assert_eq!(plan["blocked"], false);
    let findings = plan["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["code"] == "LOADER_UNVERIFIED"));
    assert!(findings.iter().all(|f| f["code"] != "MISSING_PROVIDER"));

    let choice = h.ok(
        "previewModSelection",
        json!({
            "modId":hud_import["modId"],
            "selection":{"buildId":hud_import["buildId"],"options":{"enabled":[0],"children":{}}},
        }),
    );
    h.commit("commitModSelection", &choice);
    let plan = h.ok("analyze", json!({}));
    assert_eq!(plan["blocked"], false);
    let warning = plan["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["code"] == "MISSING_PROVIDER")
        .unwrap();
    assert!(warning["text"].as_str().unwrap().contains("请启用已核验的"));
}

#[test]
fn releasing_a_source_or_an_export_parent_invalidates_its_previews() {
    let mut h = Harness::new();
    let pool = h.base.join("set");
    fs::create_dir(&pool).unwrap();
    let item = fixture(&pool, "One", &id(), 1);
    let root = h.grant(&pool, "package");
    let choices = h.ok("discoverPackages", json!({"sourceRef":root}));
    let child = &choices["candidates"][0]["sourceRef"];
    let scan = h.ok("scanSources", json!({"sourceRef":child}));
    let import = h.preview(&scan, true, &[0]);
    h.ok("release", json!({"refs":[root]}));
    assert_eq!(
        h.request("commitImport", token(&import))["error"]["code"],
        "PREVIEW_STALE"
    );
    assert_eq!(
        h.request("scanSources", json!({"sourceRef":child}))["error"]["code"],
        "REF_EXPIRED"
    );
    assert_eq!(h.state()["mods"], json!([]));
    h.add(&item, true, &[0]);
    let parent = h.grant(&h.base.join("out"), "exportParent");
    let plan = h.ok(
        "makePlan",
        json!({"name":"release","exportParentRef":parent}),
    );
    h.ok("release", json!({"refs":[parent]}));
    assert_eq!(
        h.request("applyPlan", token(&plan))["error"]["code"],
        "PREVIEW_STALE"
    );
    assert!(!h.base.join("out/release").exists());
}

#[test]
fn grant_does_not_follow_same_name_replacements_or_accept_a_deep_game_subfolder() {
    let mut h = Harness::new();
    let parent = h.base.join("out");
    let reference = h.grant(&parent, "exportParent");
    fs::rename(&parent, h.base.join("previous")).unwrap();
    fs::create_dir(&parent).unwrap();
    assert_eq!(
        h.request(
            "makePlan",
            json!({"name":"swapped","exportParentRef":reference})
        )["error"]["code"],
        "TARGET_CHANGED"
    );
    let source = h.base.join("sample.zip");
    fs::write(&source, b"synthetic original").unwrap();
    let source_ref = h.grant(&source, "package");
    fs::rename(&source, h.base.join("old.zip")).unwrap();
    fs::write(&source, b"replacement").unwrap();
    assert_eq!(
        h.request("scanSources", json!({"sourceRef":source_ref}))["error"]["code"],
        "SOURCE_CHANGED"
    );
    let game = h.base.join("fake-install");
    let deep = game.join("data/a/b/c/d");
    fs::create_dir_all(&deep).unwrap();
    fs::create_dir(game.join("bin")).unwrap();
    fs::write(game.join("bin/helldivers2.exe"), b"empty marker only").unwrap();
    assert!(divecrate::store::Store::open(&deep, true).is_err());
    let game_ref = h.grant(&deep, "exportParent");
    assert_eq!(
        h.request("makePlan", json!({"name":"bad","exportParentRef":game_ref}))["error"]["code"],
        "BAD_TARGET"
    );
    assert!(fs::read_dir(deep).unwrap().next().is_none());
    h.ok("closeSession", json!({}));
    h.session = Session::new(&h.base.join("app")).unwrap();
    h.sid.clear();
    h.sid = h.ok("openSession", json!({}))["sessionId"]
        .as_str()
        .unwrap()
        .into();
    let selected = h.grant(&parent, "workspaceRoot");
    fs::rename(&parent, h.base.join("another")).unwrap();
    fs::create_dir(&parent).unwrap();
    assert_eq!(
        h.request(
            "bindWorkspace",
            json!({"mode":"create","workspaceRootRef":selected})
        )["error"]["code"],
        "TARGET_CHANGED"
    );
    assert!(fs::read_dir(&parent).unwrap().next().is_none());
}

#[test]
fn desktop_distinguishes_unrecognized_patch_format_from_truncation() {
    let mut h = Harness::new();
    let source = fixture(&h.base, "Bad", &id(), 0);
    let r = h.grant(&source, "package");
    for (header, code) in [(1_u32, "UNSUPPORTED_PATCH"), (0xf0000011, "BAD_PATCH")] {
        fs::write(
            source.join("main/99abcdef12345678.patch_7"),
            header.to_le_bytes(),
        )
        .unwrap();
        let response = h.request("scanSources", json!({"sourceRef":r}));
        assert_eq!(response["error"]["code"], code, "{response}");
    }
}

#[test]
fn portable_round_trip_shared_choices_and_independent_export() {
    let mut h = Harness::new();
    let guid = id();
    let original = fixture(&h.base, "潜兵 🧰", &guid, 1);
    let a = h.add(&original, true, &[0]);
    let initial = h.state();
    let b = h.add(&original, false, &[1]);
    assert_eq!(a["buildId"], b["buildId"]);
    assert_eq!(b["added"], false);
    let other = fixture(&h.base, "另一版本", &guid, 8);
    let c = h.add(&other, false, &[]);
    assert_eq!(c["modId"], a["modId"]);
    assert_ne!(a["buildId"], c["buildId"]);
    let view = h.state();
    assert_eq!(view["mods"][0]["selected"]["buildId"], a["buildId"]);
    h.ok(
        "createProfile",
        json!({"name":"拍照","copyFromId":initial["active"]}),
    );
    h.edits(json!([{"kind":"enable","modId":a["modId"],"enabled":false}]));
    let selection = json!({"modId":a["modId"],"selection":{"buildId":c["buildId"],"options":{"enabled":[0,1],"children":{}}}});
    let p = h.ok("previewModSelection", selection);
    assert_eq!(p["impacts"].as_array().unwrap().len(), 2);
    h.commit("commitModSelection", &p);
    h.reopen();
    assert_eq!(h.state()["mods"][0]["enabled"], false);
    assert!(h.ok("analyze", json!({}))["blocked"].as_bool().unwrap());
    h.ok("selectProfile", json!({"profileId":initial["active"]}));
    let state = h.state();
    assert_eq!(state["mods"][0]["selected"]["buildId"], c["buildId"]);
    assert_eq!(state["mods"][0]["enabled"], true);
    let p = h.plan("两项");
    assert_eq!(p["groups"], 2);
    assert_eq!(p["files"], 2);
    let ready = h.commit("applyPlan", &p);
    assert_eq!(ready["bytes"], 370);
    let first = h.base.join("out/两项/data/99abcdef12345678.patch_0");
    assert_eq!(fs::read(&first).unwrap()[184], 8);
    assert_eq!(
        fs::read(h.base.join("out/两项/data/99abcdef12345678.patch_1")).unwrap()[184],
        9
    );
    fs::write(&first, b"unrelated").unwrap();
    assert_eq!(h.ok("verifyLibrary", json!({}))["broken"], json!([]));
    let r = h.grant(&h.base.join("out"), "exportParent");
    assert_eq!(
        h.request("makePlan", json!({"name":"两项","exportParentRef":r}))["error"]["code"],
        "FOREIGN_TARGET"
    );
    assert_eq!(fs::read(&first).unwrap(), b"unrelated");
    h.ok("closeSession", json!({}));
    let moved = h.base.join("移动后的库");
    fs::rename(&h.data, &moved).unwrap();
    h.data = moved;
    h.session = Session::new(&h.base.join("app")).unwrap();
    h.open("open");
    assert_eq!(
        h.state()["mods"][0]["selected"]["options"]["enabled"],
        json!([0, 1])
    );
}

#[test]
fn reject_stale_changes_foreign_paths_and_unverified_bytes() {
    let mut h = Harness::new();
    let a = fixture(&h.base, "A", &id(), 0);
    let s = h.scan(&a);
    let p = h.preview(&s, true, &[0]);
    let rev = h.rev;
    patch(&a.join("main/99abcdef12345678.patch_7"), 123);
    assert_eq!(
        h.request("commitImport", token(&p))["error"]["code"],
        "SOURCE_CHANGED"
    );
    assert_eq!(rev, h.rev);
    assert_eq!(h.state()["mods"], json!([]));
    let mid = h.add(&a, true, &[0])["modId"].clone();
    let p = h.plan("输出");
    let old = h.rev;
    let key = id();
    let input = json!({"modId":mid,"displayName":"名称"});
    let result = h.send("editMetadata", input.clone(), &key, old);
    assert!(result["error"].is_null());
    assert_eq!(
        h.request("applyPlan", token(&p))["error"]["code"],
        "PREVIEW_STALE"
    );
    assert!(!h.base.join("out/输出").exists());
    let rev = h.rev;
    h.reopen();
    assert_eq!(
        h.send("editMetadata", input.clone(), &key, old)["result"],
        result["result"]
    );
    assert_eq!(h.rev, rev);
    assert_eq!(
        h.send(
            "editMetadata",
            json!({"modId":mid,"displayName":"B"}),
            &key,
            old
        )["error"]["code"],
        "KEY_REUSED"
    );
    assert_eq!(
        h.send("editMetadata", input, &id(), old)["error"]["code"],
        "STALE_REV"
    );
    let pid = h.state()["active"].clone();
    let bad=h.request("previewEdits",json!({"profileId":pid,"edits":[{"kind":"enable","modId":mid,"enabled":false},{"kind":"enable","modId":"bogus","enabled":true}]}));
    assert_eq!(bad["error"]["code"], "NOT_FOUND");
    assert_eq!(h.state()["mods"][0]["enabled"], true);
    let r = h.grant(&h.base.join("out"), "exportParent");
    for n in [
        "../escape",
        "NUL",
        ".",
        "..",
        "CON.txt",
        "x/../y",
        "NUL .txt",
        "a:stream",
    ] {
        assert_eq!(
            h.request("makePlan", json!({"name":n,"exportParentRef":r}))["error"]["code"],
            "INVALID_NAME"
        );
    }
    let plan = h.plan("输出");
    let list = h.ok(
        "listActions",
        json!({"previewRef":plan["previewRef"],"offset":0}),
    );
    let hash = list["items"][0]["sha256"].as_str().unwrap();
    fs::write(h.data.join("objects").join(hash), b"foreign").unwrap();
    assert_eq!(h.ok("verifyLibrary", json!({}))["broken"], json!([hash]));
    let export_key = id();
    let start_rev = h.rev;
    assert_eq!(
        h.send("applyPlan", token(&plan), &export_key, start_rev)["error"]["code"],
        "CONTENT_CHANGED"
    );
    assert!(!h.base.join("out/输出").exists());
    h.reopen();
    let interrupted = h.state()["pendingOutputs"][0].clone();
    assert_eq!(interrupted["name"], "输出");
    assert_eq!(interrupted["canVerify"], false);
    let staging = h
        .base
        .join("out")
        .join(interrupted["staging"].as_str().unwrap());
    assert!(staging.is_dir());
    let key_input = json!({"requestKey":export_key});
    assert_eq!(h.ok("getJob", key_input.clone())["state"], "needsReview");
    assert_eq!(
        h.send("applyPlan", token(&plan), &export_key, start_rev)["error"]["code"],
        "RESULT_UNKNOWN"
    );
    h.ok(
        "dismissOutput",
        json!({"receiptId":interrupted["receiptId"]}),
    );
    assert_eq!(h.ok("getJob", key_input)["state"], "unverified");
    assert_eq!(h.state()["pendingOutputs"], json!([]));
    assert!(staging.exists());
    assert!(!h.base.join("out/输出").exists());
}

#[test]
fn boot_rows_are_only_hints_and_distinct_owners_cannot_share_one_entry() {
    let mut h = Harness::new();
    let mut ids = Vec::new();
    for name in ["Loader A", "Loader B"] {
        let dir = fixture(&h.base, name, &id(), 0);
        let path = dir.join("main/99abcdef12345678.patch_7");
        let mut bytes = fs::read(&path).unwrap();
        for offset in [72, 112] {
            bytes[offset..offset + 8].copy_from_slice(&0xa14e8dfa2cd117e2u64.to_le_bytes());
        }
        bytes[104..112].copy_from_slice(&0xf476df93691895fau64.to_le_bytes());
        fs::write(path, bytes).unwrap();
        let mid = h.add(&dir, true, &[0])["modId"].clone();
        h.ok(
            "editMetadata",
            json!({"modId":mid,"displayName":"同名加载器"}),
        );
        assert_eq!(
            h.request("previewLoader", json!({"modId":mid}))["error"]["code"],
            "LOADER_UNRESOLVED"
        );
        ids.push(mid);
    }
    let view = h.ok("analyze", json!({}));
    assert_eq!(view["blocked"], true);
    assert!(
        view["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["code"] == "BOOT_CONFLICT")
    );
    h.edits(json!([{"kind":"enable","modId":ids[0],"enabled":false}]));
    let view = h.ok("analyze", json!({}));
    assert_eq!(view["blocked"], false);
    assert!(
        view["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["code"] == "UNKNOWN_BOOT")
    );
}

#[test]
fn multi_move_order_conflicts_and_disabled_members() {
    let mut h = Harness::new();
    let mut mods = vec![];
    for (i, n) in ["A", "B", "C"].iter().enumerate() {
        let p = fixture(&h.base, n, &id(), (i > 1) as u8);
        mods.push(h.add(&p, true, &[0])["modId"].clone())
    }
    let before = h.ok("analyze", json!({}));
    let findings = before["findings"].as_array().unwrap();
    assert!(findings.iter().any(|v| v["code"] == "SAME_CONTENT"));
    assert!(findings.iter().any(|v| v["code"] == "OVERLAP"));
    let overlap = &findings.iter().find(|v| v["code"] == "OVERLAP").unwrap()["overlap"];
    assert_eq!(overlap["left"]["modId"], mods[0]);
    assert_eq!(overlap["priorityModId"], mods[2]);
    assert_eq!(overlap["right"]["options"][0]["option"], 0);
    h.edits(json!([{"kind":"move","modIds":[mods[2],mods[0]],"before":mods[1]},{"kind":"enable","modId":mods[2],"enabled":false}]));
    let view = h.state();
    assert_eq!(view["mods"][0]["id"], mods[0]);
    assert_eq!(view["mods"][1]["id"], mods[2]);
    assert!(
        !h.ok("analyze", json!({}))["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["code"] == "OVERLAP")
    );
    assert_eq!(h.ok("verifyLibrary", json!({}))["objects"], 3);
}

#[test]
fn output_order_follows_declared_parent_child_directories_and_deduplicates_shared_assets() {
    let mut h = Harness::new();
    let source = h.base.join("order");
    fs::create_dir(&source).unwrap();
    let manifest = json!({
        "Version":1,"Name":"Order","Guid":id(),
        "Options":[
            {"Name":"First","Include":["second","shared"],
             "SubOptions":[{"Name":"Selected","Include":["child"]},{"Name":"Unselected","Include":["off"]}]},
            {"Name":"Last","Include":["first","shared","common"]}
        ]
    });
    fs::write(source.join("manifest.json"), manifest.to_string()).unwrap();
    for (name, marker) in [
        ("second/99abcdef12345678.patch_9", 11),
        ("second/99abcdef12345678.patch_2", 12),
        ("second/1234567890123456.patch_5", 13),
        ("shared/99abcdef12345678.patch_0", 14),
        ("child/99abcdef12345678.patch_1", 15),
        ("off/99abcdef12345678.patch_0", 16),
        ("first/99abcdef12345678.patch_0", 17),
        ("common/99abcdef12345678.patch_0", 18),
    ] {
        patch(&source.join(name), marker);
    }
    let scan = h.scan(&source);
    let p = h.ok("previewImport", json!({
        "scanRef":scan["scanRef"],
        "choice":{"options":{"enabled":[0,1],"children":{"0":0}},"enable":true,"independent":false},
    }));
    h.commit("commitImport", &p);
    let expected = [
        "second/99abcdef12345678.patch_2",
        "second/99abcdef12345678.patch_9",
        "shared/99abcdef12345678.patch_0",
        "child/99abcdef12345678.patch_1",
        "first/99abcdef12345678.patch_0",
        "common/99abcdef12345678.patch_0",
    ];
    let preview = h.ok("previewDeployment", json!({}));
    let actions = h.ok(
        "listActions",
        json!({"previewRef":preview["previewRef"],"offset":0}),
    );
    let actions = actions["items"].as_array().unwrap();
    assert_eq!(actions.len(), 7);
    let primary = actions
        .iter()
        .filter(|row| {
            row["output"]
                .as_str()
                .unwrap()
                .starts_with("99abcdef12345678")
        })
        .collect::<Vec<_>>();
    for (slot, (action, raw)) in primary.into_iter().zip(expected).enumerate() {
        assert_eq!(action["source"], raw);
        assert_eq!(action["output"], format!("99abcdef12345678.patch_{slot}"));
    }
    assert!(
        actions
            .iter()
            .any(|row| row["output"] == "1234567890123456.patch_0")
    );
}

#[test]
fn second_writer_and_unrelated_directory_are_refused() {
    let h = Harness::new();
    assert!(divecrate::store::Store::open(&h.data, false).is_err());
    let out = h.base.join("out");
    fs::write(out.join("保留.txt"), b"mine").unwrap();
    assert!(divecrate::store::Store::open(&out, true).is_err());
    assert!(divecrate::store::Store::open(&out, false).is_err());
    assert_eq!(fs::read_dir(out).unwrap().count(), 1);
}

#[test]
fn publishing_preserves_existing_files_and_empty_directories() {
    let scratch = workspace_temp();
    let from = scratch.path().join("staged");
    let to = scratch.path().join("existing");

    fs::write(&from, b"new bytes").unwrap();
    fs::write(&to, b"existing bytes").unwrap();
    assert!(divecrate::fsx::publish_new(&from, &to).is_err());
    assert_eq!(fs::read(&from).unwrap(), b"new bytes");
    assert_eq!(fs::read(&to).unwrap(), b"existing bytes");

    fs::remove_file(&from).unwrap();
    fs::remove_file(&to).unwrap();
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    fs::write(from.join("file"), b"staged directory").unwrap();
    let identity = divecrate::fsx::directory_id(&to).unwrap();
    assert!(divecrate::fsx::publish_new(&from, &to).is_err());
    assert_eq!(fs::read(from.join("file")).unwrap(), b"staged directory");
    assert_eq!(divecrate::fsx::directory_id(&to).unwrap(), identity);
    assert!(fs::read_dir(&to).unwrap().next().is_none());
}
