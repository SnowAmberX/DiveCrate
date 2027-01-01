use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Create,
    Replace,
    Remove,
    Record,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    mod_id: Option<String>,
    name: String,
    create: usize,
    replace: usize,
    remove: usize,
    record: usize,
    before_files: usize,
    after_files: usize,
    content_added: usize,
    content_removed: usize,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Content<'a> {
    build: &'a str,
    path: &'a str,
    sha256: &'a str,
    bytes: u64,
}

impl<'a> From<&'a Desired> for Content<'a> {
    fn from(file: &'a Desired) -> Self {
        Self {
            build: &file.build,
            path: &file.path_in_build,
            sha256: &file.data.hash,
            bytes: file.data.size,
        }
    }
}

impl<'a> From<&'a plan::Action> for Content<'a> {
    fn from(file: &'a plan::Action) -> Self {
        Self {
            build: &file.build_id,
            path: &file.source,
            sha256: &file.sha256,
            bytes: file.size,
        }
    }
}

fn content_counts<'a>(files: impl Iterator<Item = Content<'a>>) -> BTreeMap<Content<'a>, usize> {
    let mut counts = BTreeMap::new();
    for file in files {
        *counts.entry(file).or_default() += 1;
    }
    counts
}

struct Groups<'a> {
    owners: BTreeMap<&'a str, &'a model::Work>,
    changes: BTreeMap<(bool, String), Group>,
}

impl<'a> Groups<'a> {
    fn new(store: &'a Store) -> Self {
        Self {
            owners: store
                .state
                .works
                .iter()
                .flat_map(|work| work.builds.iter().map(move |id| (id.as_str(), work)))
                .collect(),
            changes: BTreeMap::new(),
        }
    }

    fn add(&mut self, build: &str, change: Change) {
        let owner = self.owners.get(build);
        let key = self.key(build);
        let group = self.changes.entry(key).or_insert_with(|| Group {
            mod_id: owner.map(|work| work.id.clone()),
            name: owner.map_or_else(|| String::from("旧部署中的 MOD"), |work| work.name.clone()),
            ..Group::default()
        });
        match change {
            Change::Create => group.create += 1,
            Change::Replace => group.replace += 1,
            Change::Remove => group.remove += 1,
            Change::Record => group.record += 1,
        }
    }

    fn key(&self, build: &str) -> (bool, String) {
        self.owners
            .get(build)
            .map_or_else(|| (true, build.to_owned()), |work| (false, work.id.clone()))
    }

    fn contents<'b>(
        &mut self,
        before: impl Iterator<Item = Content<'b>>,
        after: impl Iterator<Item = Content<'b>>,
    ) {
        let before = content_counts(before);
        let after = content_counts(after);
        for (file, copies) in &before {
            let key = self.key(file.build);
            if let Some(group) = self.changes.get_mut(&key) {
                group.before_files += copies;
                group.content_removed +=
                    copies.saturating_sub(after.get(file).copied().unwrap_or(0));
            }
        }
        for (file, copies) in &after {
            let key = self.key(file.build);
            if let Some(group) = self.changes.get_mut(&key) {
                group.after_files += copies;
                group.content_added +=
                    copies.saturating_sub(before.get(file).copied().unwrap_or(0));
            }
        }
    }

    fn replace(&mut self, previous: &str, next: &str) {
        if self.owners.get(previous).map(|work| &work.id)
            != self.owners.get(next).map(|work| &work.id)
        {
            self.add(previous, Change::Remove);
        }
        self.add(next, Change::Replace);
    }

    fn record_change(&mut self, previous: &str, next: &str) {
        if self.key(previous) != self.key(next) {
            self.add(previous, Change::Record);
        }
        self.add(next, Change::Record);
    }

    fn finish(self) -> Vec<Group> {
        let mut groups = self.changes.into_values().collect::<Vec<_>>();
        groups.sort_by(|a, b| {
            let priority = |group: &Group| {
                (
                    group.create + group.replace + group.remove == 0,
                    group.content_added + group.content_removed == 0,
                )
            };
            (priority(a), &a.name, &a.mod_id).cmp(&(priority(b), &b.name, &b.mod_id))
        });
        groups
    }
}

pub(super) fn preview_groups(store: &Store, preview: &Preview) -> Value {
    let mut groups = Groups::new(store);
    for (name, next) in &preview.desired {
        match preview.existing.get(name) {
            None => groups.add(&next.build, Change::Create),
            Some(old) if !same_payload(old, next) => groups.replace(&old.wanted.build, &next.build),
            Some(old) if old.wanted != *next => {
                groups.record_change(&old.wanted.build, &next.build)
            }
            Some(_) => {}
        }
    }
    for (name, old) in &preview.existing {
        if !preview.desired.contains_key(name) {
            groups.add(&old.wanted.build, Change::Remove);
        }
    }
    groups.contents(
        preview
            .existing
            .values()
            .map(|file| Content::from(&file.wanted)),
        preview.desired.values().map(Content::from),
    );
    json!(groups.finish())
}

pub(super) fn same_contents(action: &plan::Action, item: &Owned) -> bool {
    action.sha256 == item.wanted.data.hash && action.size == item.wanted.data.size
}

pub(crate) fn comparison(store: &mut Store) -> Result<Value> {
    let plan = plan::compute(store)?;
    let settings_pending = crate::settings::game_write_pending(store)?;
    let selected = stored(store)?;
    let active = selected
        .as_ref()
        .and_then(|target| target.record.active.as_ref());
    let deployed = active.filter(|receipt| !receipt.files.is_empty());
    let mut result = json!({
        "state": "unbound",
        "analysis": plan.summary(),
        "deployed": deployed.map(|receipt| json!({
            "profile": receipt.profile.as_ref().map(|profile| json!({
                "id": profile.id,
                "name": store.state.target(&profile.id).map_or(profile.name.as_str(), |p| p.name.as_str())
            })),
            "files": receipt.files.len(),
        })),
        "groups": [],
        "settingsPending": settings_pending,
        "canLaunch": false,
    });
    let Some(target) = selected.as_ref() else {
        return Ok(result);
    };
    if target.record.pending.is_some() || target.record.releasing.is_some() {
        result["state"] = json!("pending");
        return Ok(result);
    }
    if let Err(error) = Game::open(store) {
        result["state"] = json!("unknown");
        result["reason"] = json!(error.to_string());
        return Ok(result);
    }
    if plan
        .findings
        .iter()
        .any(|finding| finding.level == "blocker" && finding.code != "EMPTY_SELECTION")
    {
        result["state"] = json!("blocked");
        return Ok(result);
    }

    let mut groups = Groups::new(store);
    let mut old = deployed
        .map(|receipt| receipt.files.iter().collect::<BTreeMap<_, _>>())
        .unwrap_or_default();
    let mut records_only = false;
    let mut different = false;
    for next in &plan.actions {
        match old.remove(&next.output) {
            None => {
                different = true;
                groups.add(&next.build_id, Change::Create);
            }
            Some(previous) if !same_contents(next, previous) => {
                different = true;
                groups.replace(&previous.wanted.build, &next.build_id);
            }
            Some(previous)
                if previous.wanted.build != next.build_id
                    || previous.wanted.path_in_build != next.source =>
            {
                records_only = true;
                groups.record_change(&previous.wanted.build, &next.build_id);
            }
            Some(_) => {}
        }
    }
    for previous in old.into_values() {
        different = true;
        groups.add(&previous.wanted.build, Change::Remove);
    }
    let state = if plan.actions.is_empty() {
        if different {
            "emptyWithDeployment"
        } else {
            "empty"
        }
    } else if different {
        "different"
    } else if records_only
        || deployed
            .and_then(|r| r.profile.as_ref())
            .is_none_or(|p| p.id != plan.profile_id)
    {
        "recordOnly"
    } else {
        "matchesRecord"
    };
    result["state"] = json!(state);
    result["canLaunch"] = json!(!settings_pending && matches!(state, "empty" | "matchesRecord"));
    groups.contents(
        deployed
            .into_iter()
            .flat_map(|receipt| receipt.files.values())
            .map(|file| Content::from(&file.wanted)),
        plan.actions.iter().map(Content::from),
    );
    result["groups"] = json!(groups.finish());
    Ok(result)
}
