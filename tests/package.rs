use divecrate::package::{Package, scan, selected};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const PATCH: &str = "9ba626afa44a3aa3.patch_0";

fn local_temp() -> TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/package-tests");
    fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}

fn put(root: &Path, name: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn scan_scratch(root: &Path, path: &str) -> anyhow::Result<Package> {
    let scratch = root.join("scratch");
    fs::create_dir_all(&scratch).unwrap();
    scan(&root.join(path), &scratch)
}

fn main_file(resource: u64, main: &[u8], stream: u32, gpu: u32) -> Vec<u8> {
    let mut bytes = vec![0; 152];
    bytes[..4].copy_from_slice(&0xF0000011_u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&1_u32.to_le_bytes());
    bytes[72..80].copy_from_slice(&resource.to_le_bytes());
    bytes[80..88].copy_from_slice(&100_u64.to_le_bytes());
    bytes[88..96].copy_from_slice(&152_u64.to_le_bytes());
    bytes[128..132].copy_from_slice(&(main.len() as u32).to_le_bytes());
    bytes[132..136].copy_from_slice(&stream.to_le_bytes());
    bytes[136..140].copy_from_slice(&gpu.to_le_bytes());
    bytes.extend_from_slice(main);
    bytes
}

fn stored_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    fn u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
            }
        }
        !crc
    }
    fn fields(bytes: &mut Vec<u8>, name: &str, data: &[u8]) {
        u16(bytes, 20);
        u16(bytes, 0x800);
        u16(bytes, 0);
        u16(bytes, 0);
        u16(bytes, 0);
        u32(bytes, crc32(data));
        u32(bytes, data.len() as u32);
        u32(bytes, data.len() as u32);
        u16(bytes, name.len() as u16);
        u16(bytes, 0);
    }
    let mut bytes = Vec::new();
    let mut central = Vec::new();
    for (name, data, mode) in entries {
        let offset = bytes.len() as u32;
        u32(&mut bytes, 0x04034b50);
        fields(&mut bytes, name, data);
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(data);

        u32(&mut central, 0x02014b50);
        u16(&mut central, (3 << 8) | 20);
        fields(&mut central, name, data);
        u16(&mut central, 0);
        u16(&mut central, 0);
        u16(&mut central, 0);
        u32(&mut central, mode << 16);
        u32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = bytes.len() as u32;
    bytes.extend_from_slice(&central);
    u32(&mut bytes, 0x06054b50);
    u16(&mut bytes, 0);
    u16(&mut bytes, 0);
    u16(&mut bytes, entries.len() as u16);
    u16(&mut bytes, entries.len() as u16);
    u32(&mut bytes, central.len() as u32);
    u32(&mut bytes, central_offset);
    u16(&mut bytes, 0);
    bytes
}

fn selected_numbers(package: &Package, choices: &[(usize, Option<usize>)]) -> Vec<u32> {
    selected(package, &BTreeMap::from_iter(choices.iter().copied()))
        .unwrap()
        .iter()
        .map(|index| package.groups[*index].number)
        .collect()
}

#[test]
fn modern_options_stop_at_nested_include_and_share_explicit_references() {
    let directory = local_temp();
    let root = directory.path();
    put(
        root,
        "source/wrapper/manifest.json",
        r#"{
            "Version":1,"Name":"Component test","Guid":"c1ea8f9a-3413-4472-889b-66085593870a",
            "Options":[
                {"Name":"Parent","Include":["Parent"],"SubOptions":[
                    {"Name":"Red","Include":["Parent/Red"]},
                    {"Name":"Blue","Include":["Parent/Blue"]}
                ]},
                {"Name":"Shared red","Include":["Parent/Red"]},
                {"Name":"Missing directory","Include":["parent/red"]}
            ]
        }"#,
    );
    for (number, dirname) in [
        (0, ""),
        (1, "Parent/ordinary"),
        (2, "Parent/Red/nested"),
        (3, "Parent/Blue"),
        (4, "Undeclared"),
    ] {
        let dirname = if dirname.is_empty() {
            String::new()
        } else {
            format!("{dirname}/")
        };
        put(
            root,
            &format!("source/wrapper/{dirname}9ba626afa44a3aa3.patch_{number}"),
            main_file(number, b"", 0, 0),
        );
    }
    put(root, "source/wrapper/Setup.exe", b"never load");
    let package = scan_scratch(root, "source").unwrap();
    assert_eq!(package.name, "Component test");
    assert_eq!(package.options[3].include, ["."]);
    assert!(package.warnings.iter().any(|s| s.contains("Setup.exe")));
    assert!(package.warnings.iter().any(|s| s.contains("parent/red")));
    assert!(selected_numbers(&package, &[]).is_empty());
    assert_eq!(
        selected_numbers(&package, &[(0, Some(0)), (1, None)]),
        [1, 2]
    );
    assert_eq!(
        selected_numbers(&package, &[(0, Some(1)), (3, None)]),
        [0, 1, 3]
    );
    assert_eq!(selected_numbers(&package, &[(1, None)]), [2]);
    for input in [
        BTreeMap::from([(0, None)]),
        BTreeMap::from([(0, Some(2))]),
        BTreeMap::from([(2, None)]),
    ] {
        assert!(
            selected(&package, &input)
                .unwrap_err()
                .to_string()
                .contains("UNRESOLVED_CHOICE")
        );
    }
}

#[test]
fn legacy_variants_are_exclusive_and_bare_wrappers_use_inner_name() {
    let directory = local_temp();
    let root = directory.path();
    let patch = main_file(20, b"literal resource", 0, 0);
    put(
        root,
        "legacy/manifest.json",
        r#"{"Name":"Legacy","Options":["Plain","Alternate"]}"#,
    );
    put(root, &format!("legacy/Plain/{PATCH}"), &patch);
    put(root, "legacy/Alternate/9ba626afa44a3aa3.patch_1", &patch);
    let package = scan_scratch(root, "legacy").unwrap();
    assert_eq!(package.options.len(), 1);
    assert_eq!(selected_numbers(&package, &[(0, Some(0))]), [0]);
    assert_eq!(selected_numbers(&package, &[(0, Some(1))]), [1]);
    put(root, &format!("bare/bundle/actual/{PATCH}"), &patch);
    let bare = scan_scratch(root, "bare").unwrap();
    assert_eq!(bare.name, "actual");
    assert_eq!(selected_numbers(&bare, &[]), [0]);
    put(root, &format!("bare/other/{PATCH}"), patch);
    assert!(
        scan_scratch(root, "bare")
            .unwrap_err()
            .to_string()
            .contains("MULTIPLE_PACKAGES")
    );
}

#[test]
fn folder_and_zip_have_the_same_payload_and_domain_separated_index() {
    let directory = local_temp();
    let root = directory.path();
    let patch = main_file(20, b"a", 1, 1);
    let empty = main_file(20, b"abc", 0, 0);
    let files: [(&str, &[u8], u32); 4] = [
        ("wrap/9ba626afa44a3aa3.patch_0", &patch, 0o100644),
        ("wrap/9ba626afa44a3aa3.patch_0.stream", b"b", 0o100644),
        (
            "wrap/9ba626afa44a3aa3.patch_0.gpu_resources",
            b"c",
            0o100644,
        ),
        ("wrap/9ba626afa44a3aa3.patch_1", &empty, 0o100644),
    ];
    for (path, data, _) in files {
        put(root, &format!("folder/{path}"), data);
    }
    let mut archive_entries = vec![("wrap/", b"".as_slice(), 0o040755)];
    archive_entries.extend(files);
    put(root, "renamed.dat", stored_zip(&archive_entries));
    let folder = scan_scratch(root, "folder").unwrap();
    let zip = scan_scratch(root, "renamed.dat").unwrap();
    assert!(
        zip.warnings
            .iter()
            .any(|message| message.contains("扩展名"))
    );
    assert_eq!(
        serde_json::to_value(folder.groups).unwrap(),
        serde_json::to_value(&zip.groups).unwrap()
    );
    assert_ne!(
        zip.groups[0].resources[0].hash,
        zip.groups[1].resources[0].hash
    );
    assert!(
        zip.groups[0].files[0]
            .source
            .starts_with(root.join("scratch"))
    );
    assert_eq!(fs::read(&zip.groups[0].files[0].source).unwrap(), patch);
}

#[test]
fn zip_packaged_settings_are_bounded_metadata_outside_the_payload_identity() {
    let directory = local_temp();
    let root = directory.path();
    let patch = main_file(42, b"isolated fixture", 0, 0);
    let manifest = br#"{"Version":1,"Name":"Test package"}"#;
    let descriptor = br#"{"title":"Glow","settings":"glow_settings.txt","version":"1.2.3","options":[{"key":"glow","type":"toggle","default":true}]}"#;
    let oversized = vec![b' '; 1024 * 1024 + 1];
    let base = [
        ("mod/manifest.json", manifest.as_slice(), 0o100644),
        ("mod/9ba626afa44a3aa3.patch_0", patch.as_slice(), 0o100644),
    ];
    put(root, "base.zip", stored_zip(&base));
    let mut with_settings = base.to_vec();
    with_settings.extend([
        ("mod/glow_options.json", descriptor.as_slice(), 0o100644),
        ("mod/glow_settings.txt", b"glow=false\r\n#end\r\n", 0o100644),
        ("mod/oversized_options.json", oversized.as_slice(), 0o100644),
        ("outside/glow_options.json", descriptor.as_slice(), 0o100644),
    ]);
    put(root, "settings.zip", stored_zip(&with_settings));
    let without = scan_scratch(root, "base.zip").unwrap();
    let with = scan_scratch(root, "settings.zip").unwrap();
    assert_eq!(
        divecrate::model::fingerprint(&without).unwrap(),
        divecrate::model::fingerprint(&with).unwrap()
    );
    assert_eq!(with.groups.len(), 1);
    assert_eq!(with.groups[0].files.len(), 1);
    let json = serde_json::to_value(&with).unwrap();
    let previews = json["settingsPreviews"].as_array().unwrap();
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0]["id"], "glow");
    assert_eq!(previews[0]["fields"][0]["defaultValue"], "true");
    assert_eq!(previews[0]["fields"][0]["hasValue"], false);
    assert_eq!(previews[0]["fields"][0]["readOnly"], true);
}

#[test]
fn disallowed_zip_paths_links_and_normalization_collisions_leave_no_staging() {
    let directory = local_temp();
    let root = directory.path();
    let patch = main_file(20, b"", 0, 0);
    let names = [
        "../outside",
        "/absolute",
        "\\\\host\\share\\file",
        "C:\\absolute",
        "aux.txt",
        "com¹.txt",
        "normal:stream",
        "dir//file",
        "folder./name",
        "dir/name ",
        "invisible\0suffix",
    ];
    for name in names {
        put(
            root,
            "unsafe.zip",
            stored_zip(&[(PATCH, &patch, 0o100644), (name, b"x", 0o100644)]),
        );
        let result = scan_scratch(root, "unsafe.zip");
        assert!(result.is_err(), "包接受了非法路径 {name:?}");
        assert!(
            fs::read_dir(root.join("scratch")).unwrap().next().is_none(),
            "暂存未清理 {name:?}"
        );
    }
    for (left, right) in [
        ("Foo/a", "foo/b"),
        ("caf\u{e9}/a", "cafe\u{301}/b"),
        ("same", "same/child"),
        ("dup", "dup"),
    ] {
        put(
            root,
            "unsafe.zip",
            stored_zip(&[
                (PATCH, &patch, 0o100644),
                (left, b"x", 0o100644),
                (right, b"y", 0o100644),
            ]),
        );
        let error = scan_scratch(root, "unsafe.zip")
            .expect_err(&format!("包接受了重名路径 {left:?} {right:?}"));
        assert!(format!("{error:#}").contains("UNSAFE_PATH"), "{error:#}");
        assert!(fs::read_dir(root.join("scratch")).unwrap().next().is_none());
    }
    put(
        root,
        "unsafe.zip",
        stored_zip(&[(PATCH, &patch, 0o100644), ("link", b"../outside", 0o120777)]),
    );
    assert!(scan_scratch(root, "unsafe.zip").is_err());
    assert!(!root.join("outside").exists());
}

#[test]
fn folder_refuses_hardlinks_and_nested_scratch() {
    let directory = local_temp();
    let root = directory.path();
    put(root, "external", main_file(20, b"", 0, 0));
    fs::create_dir(root.join("source")).unwrap();
    fs::hard_link(root.join("external"), root.join("source").join(PATCH)).unwrap();
    let result = scan_scratch(root, "source").unwrap_err();
    assert!(format!("{result:#}").contains("UNSAFE_PATH"));
    assert!(fs::read_dir(root.join("scratch")).unwrap().next().is_none());

    let nested_scratch = root.join("source/scratch");
    fs::create_dir(&nested_scratch).unwrap();
    let error = scan(&root.join("source"), &nested_scratch).unwrap_err();
    assert!(format!("{error:#}").contains("来源目录包含读包暂存目录"));
}

#[test]
fn patch_header_table_offset_missing_companion_and_orphan_are_blocked() {
    let directory = local_temp();
    let root = directory.path();
    let cases = [
        ("short", vec![0x11, 0, 0, 0xf0], "BAD_PATCH"),
        ("unknown", vec![1, 0, 0, 0xf0], "UNSUPPORTED_PATCH"),
        ("missing", main_file(1, b"", 1, 0), "BAD_PATCH"),
        (
            "truncated",
            main_file(1, b"", 0, 0)[..140].to_vec(),
            "BAD_PATCH",
        ),
        (
            "count",
            {
                let mut patch = main_file(1, b"", 0, 0);
                patch[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
                patch
            },
            "PACKAGE_LIMIT",
        ),
        (
            "offset",
            {
                let mut patch = main_file(1, b"x", 0, 0);
                patch[88..96].copy_from_slice(&u64::MAX.to_le_bytes());
                patch
            },
            "BAD_PATCH",
        ),
    ];
    for (folder, bytes, code) in cases {
        put(root, &format!("{folder}/{PATCH}"), bytes);
        let error = scan_scratch(root, folder).unwrap_err();
        assert!(format!("{error:#}").contains(code), "{folder}: {error:#}");
    }
    put(root, &format!("orphan/{PATCH}.stream"), b"");
    assert!(
        scan_scratch(root, "orphan")
            .unwrap_err()
            .to_string()
            .contains("孤立伴随")
    );
    put(root, &format!("ambiguous/{PATCH}"), main_file(1, b"", 0, 0));
    put(
        root,
        "ambiguous/9ba626afa44a3aa3.patch_00",
        main_file(1, b"", 0, 0),
    );
    assert!(
        scan_scratch(root, "ambiguous")
            .unwrap_err()
            .to_string()
            .contains("原始编号")
    );
}

fn tally(package: &Package, choices: &[(usize, Option<usize>)]) -> (usize, usize, u64, usize) {
    let selected = selected(package, &BTreeMap::from_iter(choices.iter().copied())).unwrap();
    let mut tally = (selected.len(), 0, 0, 0);
    for group in selected.into_iter().map(|i| &package.groups[i]) {
        tally.1 += group.files.len();
        tally.2 += group.files.iter().map(|file| file.size).sum::<u64>();
        tally.3 += group.resources.len();
    }
    tally
}

#[test]
#[ignore = "requires DIVECRATE_HUD_FIXTURES pointing to the local HolographicHUD and BFV samples"]
fn local_hud_and_bfv_reproduce_documented_counts_and_resource_intersection() {
    let directory = local_temp();
    let fixtures = PathBuf::from(std::env::var_os("DIVECRATE_HUD_FIXTURES").expect("fixture root"));
    let hud = scan(&fixtures.join("HolographicHUD.rar"), directory.path()).unwrap();
    assert_eq!(
        hud.guid.as_deref(),
        Some("34ab766f-32fb-40f9-a278-f0d9f4efbe73")
    );
    assert_eq!(
        tally(&hud, &[(0, None), (3, None), (4, None)]),
        (14, 40, 422_996_080, 10_660)
    );
    assert_eq!(tally(&hud, &[(0, None)]), (7, 19, 363_364_656, 10_623));
    assert_eq!(
        tally(
            &hud,
            &[
                (0, None),
                (1, None),
                (2, None),
                (3, None),
                (4, None),
                (5, None)
            ]
        ),
        (27, 79, 484_940_501, 10_751)
    );
    assert_eq!(
        hud.groups
            .iter()
            .flat_map(|group| &group.files)
            .filter(|file| file.size == 0)
            .count(),
        30
    );
    let mut frequencies: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for group in &hud.groups {
        for resource in &group.resources {
            frequencies
                .entry((resource.kind, resource.name))
                .or_default()
                .push(group.number);
        }
    }
    let duplicate: Vec<_> = frequencies
        .iter()
        .filter(|(_, groups)| groups.len() > 1)
        .collect();
    assert_eq!(
        duplicate,
        vec![(&(0xeac0b497876adedf, 0x2e9301e801a628f0), &vec![40, 41])]
    );
    let mut versions = Vec::new();
    for (version, count) in [("original", 19), ("fixed", 18)] {
        let path = fixtures.join(format!("BFV-atlas-fix/BFV-1.26.2-{version}.zip"));
        let package = scan(&path, directory.path()).unwrap();
        assert_eq!(
            package.guid.as_deref(),
            Some("7a3d5e21-0f6b-4c98-a1e4-5b2c8d9f0e63")
        );
        assert_eq!(tally(&package, &[(0, None)]).3, count);
        assert!(
            package
                .groups
                .iter()
                .flat_map(|group| &group.resources)
                .all(|resource| !frequencies.contains_key(&(resource.kind, resource.name)))
        );
        versions.push(
            package
                .groups
                .into_iter()
                .flat_map(|g| g.files)
                .map(|f| (f.path, f.sha256))
                .collect::<BTreeMap<_, _>>(),
        );
    }
    let difference: BTreeSet<_> = versions[0]
        .iter()
        .filter(|(path, hash)| versions[1].get(*path) != Some(*hash))
        .map(|(path, _)| path.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(
        difference,
        BTreeSet::from([PATCH, "9ba626afa44a3aa3.patch_0.gpu_resources"])
    );
}

#[test]
#[ignore = "requires DIVECRATE_ARSENAL_MODS pointing to the local Arsenal MOD fixture directory"]
fn local_arsenal_megumin_suboptions_and_mdl_program_exclusion() {
    let directory = local_temp();
    let source =
        PathBuf::from(std::env::var_os("DIVECRATE_ARSENAL_MODS").expect("arsenal fixture root"));
    let entries = fs::read_dir(source)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    let megumin = entries
        .iter()
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Megumin Hellbomb fully combination")
        })
        .unwrap();
    let mdl = entries
        .iter()
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("MDL3-3.6.0-dev.1-preview-Data-Hub-0.7_")
        })
        .unwrap();
    let package = scan(megumin, directory.path()).unwrap();
    assert_eq!(package.options[0].children.len(), 2);
    for variant in 0..2 {
        let child = &package.options[0].children[variant];
        let other = &package.options[0].children[1 - variant];
        let groups = selected(&package, &BTreeMap::from([(0, Some(variant))])).unwrap();
        assert!(!groups.is_empty());
        let files = groups
            .iter()
            .flat_map(|group| &package.groups[*group].files)
            .collect::<Vec<_>>();
        assert!(
            files
                .iter()
                .any(|asset| asset.path.starts_with(&child.include[0]))
        );
        assert!(
            files
                .iter()
                .all(|asset| !asset.path.starts_with(&other.include[0]))
        );
    }
    let mdl = scan(mdl, directory.path()).unwrap();
    assert!(
        mdl.warnings
            .iter()
            .any(|warning| warning.contains("MDL3Setup.exe"))
    );
    assert!(
        mdl.groups
            .iter()
            .flat_map(|group| &group.files)
            .all(|asset| !asset.path.ends_with(".exe"))
    );
}
