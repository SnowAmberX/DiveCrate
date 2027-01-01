//! Local update-source metadata. Network requests belong to the desktop client.
use crate::{
    model::{self, Work},
    package::Package,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MDL_GITHUB: &str = "Zer0TheObserver/MDL3-preview";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sources {
    pub github: Option<String>,
    pub nexus: Option<u32>,
}

impl Sources {
    pub fn parse(github: &str, nexus: &str) -> Result<Self> {
        let github = github.trim();
        let github = if github.is_empty() {
            None
        } else {
            let repo = github
                .strip_prefix("https://github.com/")
                .unwrap_or(github)
                .trim_end_matches('/');
            let (owner, name) = repo.split_once('/').unwrap_or_default();
            ensure!(
                !owner.is_empty()
                    && owner.len() <= 39
                    && owner
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && owner
                        .as_bytes()
                        .last()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && owner
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && !name.is_empty()
                    && name.len() <= 100
                    && !matches!(name, "." | "..")
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                "BAD_INPUT 请输入 GitHub 仓库地址或 owner/repo"
            );
            Some(repo.to_owned())
        };
        let nexus = nexus.trim();
        let nexus = if nexus.is_empty() {
            None
        } else {
            let id = nexus
                .strip_prefix("https://www.nexusmods.com/helldivers2/mods/")
                .or_else(|| nexus.strip_prefix("https://nexusmods.com/helldivers2/mods/"))
                .map_or(nexus, |path| {
                    path.split(['?', '#', '/']).next().unwrap_or_default()
                });
            Some(nexus_id(id).ok_or_else(|| {
                anyhow::anyhow!("BAD_INPUT 请输入绝地潜兵 2 的 Nexus 作品地址或编号")
            })?)
        };
        Ok(Self { github, nexus })
    }
}

fn nexus_id(text: &str) -> Option<u32> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok().filter(|n| *n > 0)
    } else {
        None
    }
}

pub(crate) fn valid_version(version: &str) -> bool {
    version.chars().count() <= 80 && !version.chars().any(char::is_control)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub sources: Sources,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub versions: BTreeMap<String, String>,
}

pub(crate) fn save(work: &mut Work, sources: Sources, version: String) -> bool {
    let build = &work.selected.build_id;
    if work.update_settings.as_ref().is_some_and(|saved| {
        saved.sources == sources && saved.versions.get(build) == Some(&version)
    }) {
        return false;
    }
    let settings = work.update_settings.get_or_insert_with(Settings::default);
    settings.sources = sources;
    settings.versions.insert(build.clone(), version);
    true
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Current {
    #[serde(flatten)]
    pub sources: Sources,
    pub version: Option<String>,
    pub ambiguous_nexus: bool,
}

pub(crate) fn current(work: &Work, package: &Package) -> Current {
    let build = &work.selected.build_id;
    let mdl = match model::recognize_loader(package) {
        model::LoaderRecognition::Known(release) => Some(release),
        _ => None,
    };
    let records = work
        .arsenal_sources
        .iter()
        .filter(|record| record.build_id == *build);
    let nexus_records: Vec<_> = records
        .filter_map(|record| {
            let raw = record.source.nexus_data.get("modId")?;
            let id = raw.as_str().and_then(nexus_id).or_else(|| {
                raw.as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                    .filter(|id| *id > 0)
            })?;
            Some((
                id,
                record
                    .source
                    .nexus_data
                    .get("version")
                    .and_then(|version| version.as_str()),
            ))
        })
        .collect();
    let ids: BTreeSet<_> = nexus_records.iter().map(|(id, _)| *id).collect();
    let sources = work.update_settings.as_ref().map_or_else(
        || Sources {
            github: mdl.map(|_| MDL_GITHUB.to_owned()),
            nexus: (ids.len() == 1).then(|| ids.first().copied()).flatten(),
        },
        |settings| settings.sources.clone(),
    );
    let versions: BTreeSet<_> = nexus_records
        .iter()
        .filter(|(id, _)| Some(*id) == sources.nexus)
        .filter_map(|(_, version)| *version)
        .map(str::trim)
        .filter(|version| !version.is_empty() && valid_version(version))
        .collect();
    let version = work
        .update_settings
        .as_ref()
        .and_then(|settings| settings.versions.get(build))
        .cloned()
        .or_else(|| mdl.map(|release| release.version.to_owned()))
        .or_else(|| (versions.len() == 1).then(|| versions.first().unwrap().to_string()));
    Current {
        ambiguous_nexus: sources.nexus.is_none() && ids.len() > 1 && work.update_settings.is_none(),
        sources,
        version: version.filter(|version| !version.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supported_public_sources_are_accepted() {
        assert_eq!(
            Sources::parse(
                "https://github.com/User/project/",
                "https://www.nexusmods.com/helldivers2/mods/20017?tab=files"
            )
            .unwrap(),
            Sources {
                github: Some("User/project".into()),
                nexus: Some(20017)
            }
        );
        for github in [
            "https://github.com@host.test/a/b",
            "a/..",
            "a/b?private",
            "a/b%2Fz",
            "https://github.com/a/b/releases",
            "file:///test",
        ] {
            assert!(Sources::parse(github, "").is_err(), "{github}");
        }
        assert!(
            Sources::parse("", "https://www.nexusmods.com/skyrimspecialedition/mods/4").is_err()
        );
        assert!(Sources::parse("", "0").is_err());
    }

    #[test]
    fn migrated_nexus_defaults_only_use_the_selected_build_and_unambiguous_records() {
        let package: Package = serde_json::from_value(serde_json::json!({
            "guid": null, "name":"Fixture", "description":"",
            "options":[], "groups":[], "warnings":[]
        }))
        .unwrap();
        let mut work: Work = serde_json::from_value(serde_json::json!({
            "id":"work","name":"Fixture","guid":null,"loader":false,"builds":["new","old"],
            "selected":{"buildId":"new","options":{}},
            "arsenalSources":[
                {"buildId":"other","tags":[],"nexusData":{"modId":3,"version":"1.0"}},
                {"buildId":"new","tags":[],"nexusData":{"modId":"4","version":"2.0"}}
            ]
        }))
        .unwrap();
        let latest = current(&work, &package);
        assert_eq!(latest.sources.nexus, Some(4));
        assert_eq!(latest.version.as_deref(), Some("2.0"));
        let mut conflict = work.arsenal_sources[0].clone();
        conflict.build_id = "new".into();
        let mut with_conflict = work.clone();
        with_conflict.arsenal_sources.push(conflict);
        let ambiguous = current(&with_conflict, &package);
        assert!(ambiguous.ambiguous_nexus);
        assert!(ambiguous.sources.nexus.is_none() && ambiguous.version.is_none());

        let version = latest.version.unwrap();
        assert!(save(&mut work, latest.sources.clone(), version.clone()));
        assert!(!save(&mut work, latest.sources, version));
        work.selected.build_id = "old".into();
        let old = current(&work, &package);
        assert_eq!(old.sources.nexus, Some(4));
        assert!(old.version.is_none());
    }
}
