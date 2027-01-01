use crate::{
    app::{App, Desktop},
    core::str_at,
    form::{Field, Form, Shortcut, value},
    update_transport,
};
use anyhow::{Context, Result, bail, ensure};
use divecrate::updates::{MDL_GITHUB, Sources};
use semver::Version;
use serde_json::{Value, json};

pub const DIVECRATE_GITHUB: &str = "SnowAmberX/DiveCrate";

pub enum Target {
    ModGitHub(String),
    Nexus(u32),
    DiveCrate,
}

impl Target {
    pub fn query(&self) -> Result<Value> {
        match self {
            Self::ModGitHub(repo) => update_transport::github(repo, false),
            Self::Nexus(id) => update_transport::nexus(*id),
            Self::DiveCrate => update_transport::github(DIVECRATE_GITHUB, true),
        }
    }

    fn provider(&self) -> &'static str {
        match self {
            Self::Nexus(_) => "Nexus",
            _ => "GitHub",
        }
    }

    fn page(&self) -> String {
        match self {
            Self::ModGitHub(repo) => format!("https://github.com/{repo}/releases"),
            Self::Nexus(id) => format!("https://www.nexusmods.com/helldivers2/mods/{id}?tab=files"),
            Self::DiveCrate => format!("https://github.com/{DIVECRATE_GITHUB}/releases"),
        }
    }

    fn latest(&self, data: &Value, local: &str) -> Result<Option<String>> {
        match self {
            Self::Nexus(id) => nexus_version(data, *id).map(Some),
            Self::ModGitHub(repo) => {
                github_version(data, local, repo.eq_ignore_ascii_case(MDL_GITHUB))
            }
            Self::DiveCrate => bail!("管理器版本需按发布渠道查询"),
        }
    }
}

fn version(text: &str) -> Option<Version> {
    let text = text.trim();
    if text.len() > 128 {
        return None;
    }
    let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
    if let Ok(version) = Version::parse(text) {
        return Some(version);
    }
    let end = text.find(['-', '+']).unwrap_or(text.len());
    let (core, extra) = text.split_at(end);
    if core.chars().any(|ch| !ch.is_ascii_digit() && ch != '.') {
        return None;
    }
    let padded = match core.bytes().filter(|&b| b == b'.').count() {
        0 => format!("{core}.0.0{extra}"),
        1 => format!("{core}.0{extra}"),
        _ => return None,
    };
    Version::parse(&padded).ok()
}

fn mdl_asset_version(name: &str) -> Option<&str> {
    let (version, _) = name
        .strip_prefix("MDL3-")?
        .strip_suffix(".zip")?
        .split_once("-preview-Data-Hub-")?;
    Some(version)
}

#[derive(Debug, Default, PartialEq)]
struct ManagerReleases<'a> {
    stable: Option<&'a str>,
    preview: Option<&'a str>,
}

fn manager_releases(data: &Value) -> Result<ManagerReleases<'_>> {
    let releases = data.as_array().context("GitHub 发布列表格式有误")?;
    let mut published = false;
    let mut stable = None;
    let mut preview = None;
    for release in releases {
        if release["draft"].as_bool() != Some(false) {
            continue;
        }
        published = true;
        let tag = str_at(release, "tag_name").trim();
        let Some(parsed) = version(tag) else {
            continue;
        };
        let slot = match release["prerelease"].as_bool() {
            Some(true) => &mut preview,
            _ if !parsed.pre.is_empty() => &mut preview,
            Some(false) => &mut stable,
            None => continue,
        };
        if slot
            .as_ref()
            .is_none_or(|(best, _)| parsed.cmp_precedence(best).is_gt())
        {
            *slot = Some((parsed, tag));
        }
    }
    ensure!(
        !published || stable.is_some() || preview.is_some(),
        "已有发布记录，但没有可比较的版本"
    );
    Ok(ManagerReleases {
        stable: stable.map(|(_, tag)| tag),
        preview: preview.map(|(_, tag)| tag),
    })
}

/// Provide metadata only. The desktop constructs a fixed GitHub download URL and
/// verifies the signed package independently of the network response.
pub fn catalog(manual: bool) -> Value {
    update_transport::github(DIVECRATE_GITHUB, manual)
        .and_then(|data| release_summary(&data))
        .unwrap_or_else(|e| json!({"error":e.to_string()}))
}

fn release_summary(data: &Value) -> Result<Value> {
    let releases = manager_releases(data)?;
    let mut info = json!({"stable":releases.stable,"preview":releases.preview});
    if let Some(tag) = releases.stable
        && let Some(number) = tag.strip_prefix('v')
        && let Ok(v) = Version::parse(number)
        && v.pre.is_empty()
        && v.build.is_empty()
        && let Some(row) = data.as_array().and_then(|items| {
            items.iter().find(|item| {
                item["draft"] == false && item["prerelease"] == false && item["tag_name"] == tag
            })
        })
    {
        let name = format!("DiveCrate-{number}-win-x64.zip");
        let mut matched = crate::core::rows(row, "assets")
            .iter()
            .filter(|a| a["name"] == name && a["state"] == "uploaded");
        if let Some(file) = matched.next()
            && matched.next().is_none()
            && let Some(bytes @ 1..=67_108_864) = file["size"].as_u64()
        {
            info["version"] = json!(number);
            info["bytes"] = json!(bytes);
            info["notes"] = json!(str_at(row, "body").chars().take(700).collect::<String>());
        }
    }
    Ok(info)
}

fn github_version(data: &Value, local: &str, mdl: bool) -> Result<Option<String>> {
    let releases = data.as_array().context("GitHub 发布列表格式有误")?;
    let allow_preview = mdl || version(local).is_some_and(|local| !local.pre.is_empty());
    let mut candidates = Vec::new();
    let mut published = false;
    for release in releases {
        if release["draft"].as_bool() != Some(false) {
            continue;
        }
        published = true;
        if mdl {
            for asset in crate::core::rows(release, "assets") {
                if let Some(text) = mdl_asset_version(str_at(asset, "name"))
                    && let Some(version) = version(text)
                {
                    candidates.push((version, text));
                }
            }
        } else if (allow_preview || release["prerelease"].as_bool() == Some(false))
            && let Some(parsed) = version(str_at(release, "tag_name"))
            && (allow_preview || parsed.pre.is_empty())
        {
            candidates.push((parsed, str_at(release, "tag_name")));
        }
    }
    let best = candidates
        .into_iter()
        .max_by(|(a, _), (b, _)| a.cmp_precedence(b));
    if published && best.is_none() {
        bail!(
            "已有发布记录，但没有可比较的{}版本",
            if allow_preview { "" } else { "正式" }
        );
    }
    Ok(best.map(|(_, text)| text.trim().to_owned()))
}

fn nexus_version(data: &Value, id: u32) -> Result<String> {
    if data["errors"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        bail!("Nexus 暂时无法返回这个 MOD 的版本，请核对编号或稍后重试");
    }
    let item = &data["data"]["mod"];
    ensure!(!item.is_null(), "Nexus 未找到这项公开作品");
    let found_id = item["modId"]
        .as_u64()
        .or_else(|| item["modId"].as_str()?.parse().ok());
    ensure!(found_id == Some(id.into()), "Nexus 返回的作品编号不一致");
    let text = str_at(item, "version").trim();
    ensure!(!text.is_empty(), "Nexus 未提供作品版本");
    ensure!(
        text.chars().count() <= 80 && !text.chars().any(char::is_control),
        "Nexus 返回的版本格式有误"
    );
    Ok(text.to_owned())
}

fn comparison(local: &str, latest: &str) -> &'static str {
    use std::cmp::Ordering::*;
    match (version(local), version(latest)) {
        (Some(local), Some(latest)) => match local.cmp_precedence(&latest) {
            Less => "发现更新",
            Equal => "公开版本与当前版本相同",
            Greater => "当前版本高于查询到的版本",
        },
        _ if local.is_empty() => "未填写本地版本，请自行核对",
        _ => "版本号格式不同，需手动核对",
    }
}

impl<U: Desktop> App<U> {
    fn check_prerelease(&self) -> bool {
        self.data.workspace["checkPrerelease"]
            .as_bool()
            .unwrap_or(true)
    }

    pub fn app_settings(&mut self) -> Result<()> {
        ensure!(self.data.bound(), "请先打开资料库");
        let before = self.check_prerelease();
        let mut toggle = Field::toggle("check-prerelease", "检查更新时包含测试版", Some(before));
        toggle.note = "测试版只显示发布信息，不自动安装。".into();
        let check = self.data.workspace["checkOnStartup"]
            .as_bool()
            .unwrap_or(true);
        let download = self.data.workspace["autoDownload"]
            .as_bool()
            .unwrap_or(false);
        let form = Form::new("管理器设置", "保存设置")
            .field(Field::toggle(
                "check-on-startup",
                "启动后检查管理器更新",
                Some(check),
            ))
            .field(Field::toggle(
                "auto-download",
                "后台下载新版正式包，重启安装前询问",
                Some(download),
            ))
            .field(toggle);
        let Some(answer) = self.ui.ask(&form)? else {
            return Ok(());
        };
        let enabled = match value(&answer, "check-prerelease") {
            "0" => true,
            "1" => false,
            _ => bail!("检查更新设置值无效"),
        };
        let startup = value(&answer, "check-on-startup") == "0";
        let auto = value(&answer, "auto-download") == "0";
        if enabled != before || startup != check || auto != download {
            self.core.call(
                "editUpdatePreferences",
                json!({
                    "checkPrerelease":enabled,"checkOnStartup":startup,"autoDownload":auto
                }),
            )?;
            self.data.workspace = self.core.call("getWorkspace", json!({}))?;
            self.say("管理器设置已保存", false);
        }
        Ok(())
    }

    pub fn app_updates(&mut self) -> Result<()> {
        self.update_results("DiveCrate", env!("CARGO_PKG_VERSION"), &[Target::DiveCrate])
    }

    pub fn mod_updates(&mut self, id: &str) -> Result<()> {
        let item = self.data.find_mod(id)?.clone();
        let current = &item["update"];
        let build = str_at(&item["selected"], "buildId");
        let title = str_at(&item, "name");
        let nexus = current["nexus"]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_default();
        let mut form = Form::new("检查 MOD 更新", "检查更新")
            .field(Field::heading(title))
            .field(Field::input(
                "github",
                "GitHub 仓库",
                str_at(current, "github"),
            ))
            .field(Field::input("nexus", "Nexus 作品地址或编号", nexus))
            .field(Field::input(
                "version",
                "当前构建的版本号",
                str_at(current, "version"),
            ))
            .text("任选一个或两个来源。检查时只向所选平台发送公开的仓库或作品编号。");
        if current["ambiguousNexus"].as_bool() == Some(true) {
            form.fields.push(Field::note(
                "迁入记录指向多个 Nexus 作品，请先核对正确的编号。",
            ));
        }
        form.shortcuts
            .push(Shortcut::action("保存来源", "save-update-source"));
        let Some(answer) = self.ui.validated(form, |answer| {
            let sources = Sources::parse(value(answer, "github"), value(answer, "nexus"))?;
            let version = value(answer, "version").trim();
            ensure!(
                version.chars().count() <= 80 && !version.chars().any(char::is_control),
                "版本号须为 80 个以内的可见字符"
            );
            ensure!(
                value(answer, "form-action") == "save-update-source"
                    || sources.github.is_some()
                    || sources.nexus.is_some(),
                "请先填写至少一个更新来源"
            );
            Ok(())
        })?
        else {
            return Ok(());
        };
        let local = value(&answer, "version").trim();
        let sources = Sources::parse(value(&answer, "github"), value(&answer, "nexus"))?;
        if value(&answer, "form-action") == "save-update-source" {
            let result = self.core.call(
                "editUpdateSource",
                json!({
                    "modId": id, "buildId": build, "version": local,
                    "github": sources.github.unwrap_or_default(),
                    "nexus": sources.nexus.map(|n| n.to_string()).unwrap_or_default(),
                }),
            )?;
            if result["changed"].as_bool() == Some(true) {
                self.done("已保存更新来源和当前构建版本")?;
            } else {
                self.say("更新来源和版本没有变化", false);
            }
            return Ok(());
        }
        let mut targets = Vec::new();
        if let Some(repo) = sources.github {
            targets.push(Target::ModGitHub(repo));
        }
        if let Some(id) = sources.nexus {
            targets.push(Target::Nexus(id));
        }
        self.update_results(title, local, &targets)
    }

    fn update_results(&mut self, title: &str, local: &str, targets: &[Target]) -> Result<()> {
        self.say("正在检查更新…", false);
        self.publish();
        let mut form = Form::new("更新结果", "返回")
            .field(Field::heading(title))
            .text(if local.is_empty() {
                "当前版本 · 未填写".to_owned()
            } else {
                format!("当前版本 · {local}")
            });
        form.cancel.clear();
        for target in targets {
            let result = self.ui.query_update(target);
            if matches!(target, Target::DiveCrate) {
                match result
                    .as_ref()
                    .map_err(ToString::to_string)
                    .and_then(|data| manager_releases(data).map_err(|error| error.to_string()))
                {
                    Ok(releases) if releases == ManagerReleases::default() => {
                        form.fields.push(Field::note("本次查询未找到发布版本"));
                    }
                    Ok(releases) => {
                        form.fields.push(Field::heading("正式版"));
                        form.fields.push(Field::note(releases.stable.map_or_else(
                            || "本次查询未找到正式版".into(),
                            |tag| format!("{} · {tag}", comparison(local, tag)),
                        )));
                        if self.check_prerelease() {
                            form.fields.push(Field::heading("测试版"));
                            form.fields.push(Field::note(releases.preview.map_or_else(
                                || "本次查询未找到测试版".into(),
                                |tag| format!("{} · {tag}", comparison(local, tag)),
                            )));
                        }
                    }
                    Err(error) => {
                        form.fields.push(Field::heading(target.provider()));
                        form.fields.push(Field::note(error));
                    }
                }
            } else {
                let summary = match result.and_then(|data| target.latest(&data, local)) {
                    Ok(Some(latest)) => format!("{} · {latest}", comparison(local, &latest)),
                    Ok(None) => "暂无发布版本".to_owned(),
                    Err(error) => format!("{error}"),
                };
                form.fields.push(Field::heading(target.provider()));
                form.fields.push(Field::note(summary));
            }
            form.shortcuts.push(Shortcut::action(
                &format!("打开 {}", target.provider()),
                target.provider(),
            ));
        }
        let answer = self.ui.ask(&form)?;
        if let Some(answer) = answer
            && let Some(target) = targets
                .iter()
                .find(|target| target.provider() == value(&answer, "form-action"))
        {
            open_page(&target.page())?;
        }
        self.say("检查更新完成", false);
        Ok(())
    }
}

#[cfg(windows)]
fn open_page(url: &str) -> Result<()> {
    use windows_sys::Win32::{UI::Shell::ShellExecuteW, UI::WindowsAndMessaging::SW_SHOWNORMAL};
    let url: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(result as isize > 32, "无法打开默认浏览器");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_requires_a_unique_published_stable_windows_asset() {
        let zip = json!({"name":"DiveCrate-0.5.0-win-x64.zip","state":"uploaded","size":123});
        let mut items = json!([
            {"draft":true,"tag_name":"v9.0.0","prerelease":false,"assets":[zip]},
            {"draft":false,"tag_name":"v1.0.0","prerelease":true,"assets":[zip]},
            {"draft":false,"tag_name":"v0.5.0","prerelease":false,"assets":[zip],"body":"notes"}
        ]);
        let info = release_summary(&items).unwrap();
        assert_eq!(info["version"], "0.5.0");
        assert_eq!(info["preview"], "v1.0.0");
        assert_eq!(info["bytes"], 123);
        for invalid in [json!([zip, zip]), json!([]), json!([{"name":"fake.zip"}])] {
            items[2]["assets"] = invalid;
            assert!(release_summary(&items).unwrap()["version"].is_null());
        }
    }

    #[test]
    fn compares_release_versions_and_keeps_local_release_channel() {
        let releases = json!([
            {"tag_name":"v8.0.0","draft":true,"prerelease":false},
            {"tag_name":"v2.0.0-rc.2","draft":false,"prerelease":true},
            {"tag_name":"v1.10","draft":false,"prerelease":false},
            {"tag_name":"v1.9.0","draft":false,"prerelease":false},
        ]);
        assert_eq!(
            github_version(&releases, "1.9.0", false)
                .unwrap()
                .as_deref(),
            Some("v1.10")
        );
        assert_eq!(
            github_version(&releases, "2.0.0-rc.1", false)
                .unwrap()
                .as_deref(),
            Some("v2.0.0-rc.2")
        );
        assert_eq!(comparison("1.9.0", "v1.10"), "发现更新");
        assert_eq!(comparison("1.10.0", "v1.10"), "公开版本与当前版本相同");
        assert_eq!(
            comparison("1.0.0+local", "1.0.0+new"),
            "公开版本与当前版本相同"
        );
        assert_eq!(comparison("", "2.0.0"), "未填写本地版本，请自行核对");
        assert_eq!(comparison("更新 5", "2.0.0"), "版本号格式不同，需手动核对");
        assert_eq!(github_version(&json!([]), "0.3", false).unwrap(), None);
        assert!(
            github_version(
                &json!([{"tag_name":"opaque", "draft":false, "prerelease":false}]),
                "0.3",
                false
            )
            .is_err()
        );
    }

    #[test]
    fn mdl_compares_the_program_version_from_its_assets() {
        let releases = json!([
            {"tag_name":"Normal","draft":false,"assets":[
                {"name":"MDL3-3.0.0-dev.47-preview-Data-Hub-0.6.0.zip"},
                {"name":"BFV-Hit-and-Kill-Feedback-99.0.0.zip"}
            ]},
            {"tag_name":"A8FQ","draft":false,"assets":[
                {"name":"MDL3-3.6.0-dev.10-preview-Data-Hub-0.7.5.zip"},
                {"name":"MDL3-3.6.0-dev.2-preview-Data-Hub-9.0.0.zip"}
            ]},
        ]);
        let found = Target::ModGitHub(MDL_GITHUB.to_owned())
            .latest(&releases, "3.6.0-dev.2")
            .unwrap();
        assert_eq!(found.as_deref(), Some("3.6.0-dev.10"));
        assert_eq!(
            comparison("3.6.0-dev.2", found.as_deref().unwrap()),
            "发现更新"
        );
    }

    #[test]
    fn nexus_distinguishes_a_valid_version_from_missing_or_wrong_data() {
        assert_eq!(
            nexus_version(
                &json!({"data":{"mod":{"modId":20017,"version":"2.8.10"}}}),
                20017
            )
            .unwrap(),
            "2.8.10"
        );
        assert!(
            nexus_version(
                &json!({"data":{"mod":{"modId":7,"version":"2.8.10"}}}),
                20017
            )
            .is_err()
        );
        assert!(nexus_version(&json!({"errors":[{"message":"Error"}]}), 20017).is_err());
        assert!(nexus_version(&json!({"data":{"mod":null}}), 20017).is_err());
    }

    #[test]
    #[ignore = "requests public GitHub and Nexus release metadata"]
    fn live_public_update_metadata() -> Result<()> {
        let github = Target::ModGitHub(MDL_GITHUB.into());
        let github_version = github.latest(&github.query()?, "3.6.0-dev.1")?;
        ensure!(github_version.is_some(), "MDL 的公开发布未返回可核对版本");
        let nexus = Target::Nexus(20017);
        let nexus_version = nexus
            .latest(&nexus.query()?, "")?
            .context("Nexus 未返回公开版本")?;
        println!("MDL GitHub {github_version:?}, Nexus {nexus_version}");
        Ok(())
    }

    #[test]
    #[ignore = "contacts GitHub for the DiveCrate releases and may use the existing GitHub CLI login"]
    fn live_divecrate_release_list() -> Result<()> {
        let target = Target::DiveCrate;
        let data = target.query()?;
        let count = data.as_array().context("GitHub 未返回发布列表")?.len();
        let releases = manager_releases(&data)?;
        if count == 0 {
            assert_eq!(releases, ManagerReleases::default());
        }
        println!("DiveCrate GitHub Releases: {count}");
        Ok(())
    }
}

#[test]
fn manager_keeps_formal_and_public_test_channels_separate() -> Result<()> {
    let releases = json!([
        {"tag_name":"v8.0.0", "draft":true, "prerelease":false},
        {"tag_name":"v0.5.0-beta.2", "draft":false, "prerelease":true},
        {"tag_name":"v0.4.3", "draft":false, "prerelease":false},
        {"tag_name":"v0.4.10", "draft":false, "prerelease":false},
        {"tag_name":"v0.5.0-beta.10", "draft":false, "prerelease":false},
        {"tag_name":"v0.5.0", "draft":false, "prerelease":true},
        {"tag_name":"v0.5.0", "draft":false, "prerelease":false},
        {"tag_name":"release-9", "draft":false, "prerelease":false},
        {"tag_name":"v9.0.0", "draft":false},
        {"tag_name":"v9.0.0", "prerelease":false}
    ]);
    let found = manager_releases(&releases)?;
    assert_eq!(found.stable, Some("v0.5.0"));
    assert_eq!(found.preview, Some("v0.5.0"));
    assert_eq!(
        manager_releases(&json!([{"tag_name":"v4.0.0-beta.8", "draft":false}]))?,
        ManagerReleases {
            stable: None,
            preview: Some("v4.0.0-beta.8")
        }
    );
    let old_tags = json!([
        {"tag_name":"v0.5.0-beta.2", "draft":false, "prerelease":true},
        {"tag_name":"v0.5.0-beta.10", "draft":false, "prerelease":false},
        {"tag_name":"v0.4.3", "draft":false, "prerelease":false},
        {"tag_name":"v0.10", "draft":false, "prerelease":false}
    ]);
    assert_eq!(
        manager_releases(&old_tags)?,
        ManagerReleases {
            stable: Some("v0.10"),
            preview: Some("v0.5.0-beta.10"),
        }
    );
    assert_eq!(manager_releases(&json!([]))?, ManagerReleases::default());
    assert_eq!(
        manager_releases(&json!([{"tag_name":"v10.0.0", "draft":true}]))?,
        ManagerReleases::default()
    );
    assert!(
        manager_releases(&json!([{"tag_name":"release-9", "draft":false, "prerelease":false}]))
            .is_err()
    );
    assert!(manager_releases(&json!({"message":"Not Found"})).is_err());
    Ok(())
}
