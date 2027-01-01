//! A user-owned destination is never recursively cleaned. A failed or interrupted
//! publication stays identifiable without retaining the player's absolute paths.
use crate::{
    fsx::{self, Identity},
    model,
    plan::{self, Destination, Plan},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::Path,
};

#[cfg(test)]
mod tests;

pub(crate) enum Content<'a> {
    Mods(&'a Plan),
    Settings { bytes: &'a [u8], count: usize },
}

#[derive(Serialize, Deserialize)]
struct Entry {
    identity: Identity,
    size: u64,
    hash: String,
}
impl Entry {
    fn write(path: &Path, bytes: &[u8]) -> Result<Self> {
        let mut out = File::create_new(path)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        Ok(Self {
            identity: fsx::file_id(&out)?,
            size: bytes.len() as u64,
            hash: hex::encode(Sha256::digest(bytes)),
        })
    }
    fn check(&self, path: &Path) -> Result<()> {
        let input = fsx::plain(path, true)?;
        ensure!(
            fsx::file_id(&input)? == self.identity
                && fsx::hash_to(input, std::io::sink(), self.size)? == self.hash,
            "OUTPUT_CHANGED 输出文件已被替换或修改，未继续"
        );
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
enum Inventory {
    Settings(Entry),
    Mods {
        root: Identity,
        data: Identity,
        manifest: Entry,
        instructions: Entry,
        files: BTreeMap<String, Entry>,
    },
}
fn check_names<'a>(path: &Path, expected: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut remaining: BTreeSet<_> = expected.into_iter().collect();
    for child in fs::read_dir(path)? {
        let name = child?.file_name();
        ensure!(
            name.to_str().is_some_and(|s| remaining.remove(s)),
            "OUTPUT_CHANGED 输出中出现清单外的文件，已保留现场"
        );
    }
    ensure!(
        remaining.is_empty(),
        "OUTPUT_CHANGED 输出内容不完整，已保留现场"
    );
    Ok(())
}
impl Inventory {
    fn check(&self, path: &Path) -> Result<()> {
        match self {
            Self::Settings(file) => file.check(path),
            Self::Mods {
                root,
                data,
                manifest,
                instructions,
                files,
            } => {
                fsx::is_dir_id(path, *root)?;
                let dir = path.join("data");
                fsx::is_dir_id(&dir, *data)?;
                manifest.check(&path.join("DiveCrate.json"))?;
                instructions.check(&path.join("说明.txt"))?;
                for (name, item) in files {
                    // The saved receipt may itself have been edited outside DiveCrate.
                    plan::valid_output_name(name)?;
                    item.check(&dir.join(name))?;
                }
                check_names(&dir, files.keys().map(String::as_str))?;
                check_names(path, ["DiveCrate.json", "说明.txt", "data"])?;
                fsx::is_dir_id(&dir, *data)?;
                fsx::is_dir_id(path, *root)
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    id: String,
    parent: Identity,
    name: String,
    summary: Value,
    inventory: Option<Inventory>,
}
impl Record {
    fn staging(&self) -> String {
        format!(".divecrate-{}.partial", self.id)
    }
    fn status(&self) -> Value {
        json!({"receiptId": self.id, "type":self.summary["type"], "name": self.name,
            "staging":self.staging(), "canVerify":self.inventory.is_some()})
    }
    fn decode(raw: &str) -> Result<Self> {
        let rec: Self = serde_json::from_str(raw)?;
        ensure!(
            uuid::Uuid::parse_str(&rec.id).is_ok_and(|id| id.to_string() == rec.id),
            "BAD_RECEIPT 输出凭据无效"
        );
        plan::valid_output_name(&rec.name)?;
        Ok(rec)
    }
    fn check_parent(&self, store: &Store, parent: &Path) -> Result<()> {
        store.check()?;
        fsx::is_dir_id(parent, self.parent)?;
        ensure!(
            !fsx::overlap(parent, &store.root) && !fsx::game_like(parent),
            "BAD_TARGET 导出位置不再可用，请保留现有文件"
        );
        Ok(())
    }
    fn verify_published(&self, store: &Store, parent: &Path) -> Result<()> {
        self.check_parent(store, parent)?;
        let inventory = self
            .inventory
            .as_ref()
            .context("INCOMPLETE_OUTPUT 输出未完成，已保留暂存文件")?;
        ensure!(
            matches!(fs::symlink_metadata(parent.join(self.staging())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "INCOMPLETE_OUTPUT 暂存文件仍在原处，请手动核对"
        );
        inventory
            .check(&parent.join(&self.name))
            .context("OUTPUT_CHANGED 文件不全、已被改动或并非这次输出，未补记完成")?;
        self.check_parent(store, parent)?;
        fsx::sync_directory(parent)
    }
}

pub(crate) fn has_pending(store: &Store, key: &str) -> Result<bool> {
    Ok(store
        .conn
        .prepare_cached("SELECT 1 FROM pending_publications WHERE key=?1")?
        .exists([key])?)
}
pub(crate) fn pending_list(store: &Store) -> Result<Vec<Value>> {
    let mut stmt = store
        .conn
        .prepare("SELECT body FROM pending_publications ORDER BY rowid")?;
    let mut rows = stmt.query([])?;
    let mut items = vec![];
    while let Some(row) = rows.next()? {
        items.push(Record::decode(&row.get::<_, String>(0)?)?.status());
    }
    Ok(items)
}

fn stage(store: &Store, rec: &Record, path: &Path, content: Content<'_>) -> Result<Inventory> {
    match content {
        Content::Settings { bytes, .. } => Ok(Inventory::Settings(Entry::write(path, bytes)?)),
        Content::Mods(plan) => {
            fs::create_dir(path)?;
            let root = fsx::directory_id(path)?;
            let dir = path.join("data");
            fs::create_dir(&dir)?;
            let data = fsx::directory_id(&dir)?;
            let mut files = BTreeMap::new();
            for action in &plan.actions {
                fsx::is_dir_id(&dir, data)?;
                let name = plan::valid_output_name(&action.output)?;
                let identity = fsx::copy_with_identity(
                    &store.object(&action.sha256)?,
                    &dir.join(&name),
                    action.size,
                    &action.sha256,
                )?;
                files.insert(
                    name,
                    Entry {
                        identity,
                        size: action.size,
                        hash: action.sha256.clone(),
                    },
                );
            }
            fsx::is_dir_id(path, root)?;
            let manifest = Entry::write(
                &path.join("DiveCrate.json"),
                &serde_json::to_vec_pretty(
                    &json!({"version":1,"receiptId":rec.id,"digest":rec.summary["digest"],"plan":plan}),
                )?,
            )?;
            let text = format!(
                "DiveCrate · {} · 本地独立副本\n共 {} 组，{} 个文件。来源和编号见 DiveCrate.json。\n仅供自己核对，未安装外部组件，也未授权重新分发。请遵守原 MOD 作者的许可。\n",
                plan.profile_name,
                plan.groups,
                plan.actions.len()
            );
            let instructions = Entry::write(&path.join("说明.txt"), text.as_bytes())?;
            fsx::sync_directory(&dir)?;
            fsx::sync_directory(path)?;
            Ok(Inventory::Mods {
                root,
                data,
                manifest,
                instructions,
                files,
            })
        }
    }
}

fn prepare(
    store: &Store,
    d: &Destination,
    key: &str,
    intent: &str,
    content: Content<'_>,
) -> Result<Record> {
    store.check()?;
    fsx::is_dir_id(&d.parent, d.identity)?;
    let current = plan::destination(store, &d.parent, &d.name)?;
    ensure!(current.parent == d.parent, "TARGET_CHANGED 输出位置已变化");
    let id = model::id();
    let summary = match &content {
        Content::Settings { count, .. } => {
            json!({"receiptId":id,"type":"settingsCopy","count":count})
        }
        Content::Mods(plan) => json!({"receiptId":id,"type":"mods","folder":d.name,
            "files":plan.actions.len(),"bytes":plan.bytes,"digest":model::digest(&plan)?}),
    };
    let mut rec = Record {
        id,
        parent: d.identity,
        name: d.name.clone(),
        summary,
        inventory: None,
    };
    // Persist the intended names before any write to the selected external folder.
    store.conn.execute(
        "INSERT INTO pending_publications(key,id,intent,body) VALUES(?1,?2,?3,?4)",
        params![key, rec.id, intent, serde_json::to_string(&rec)?],
    )?;
    rec.check_parent(store, &d.parent)?;
    let path = d.parent.join(rec.staging());
    rec.inventory = Some(stage(store, &rec, &path, content)?);
    fsx::sync_directory(&d.parent)?;
    ensure!(
        store.conn.execute(
            "UPDATE pending_publications SET body=?1 WHERE key=?2 AND id=?3",
            params![serde_json::to_string(&rec)?, key, rec.id]
        )? == 1,
        "BAD_RECEIPT 未能记录输出清单"
    );
    Ok(rec)
}
fn publish_ready(store: &Store, parent: &Path, rec: &Record) -> Result<()> {
    rec.check_parent(store, parent)?;
    let staging = parent.join(rec.staging());
    rec.inventory
        .as_ref()
        .context("INCOMPLETE_OUTPUT 输出尚未完成")?
        .check(&staging)?;
    rec.check_parent(store, parent)?;
    fsx::publish_new(&staging, &parent.join(&rec.name))?;
    fsx::sync_directory(parent)?;
    Ok(())
}

pub(crate) fn publish(
    store: &Store,
    d: &Destination,
    key: &str,
    intent: &str,
    content: Content<'_>,
) -> Result<Value> {
    if let Some(previous) = store.replay(key, intent)? {
        return Ok(previous);
    }
    let rec = prepare(store, d, key, intent, content)?;
    publish_ready(store, &d.parent, &rec)?;
    rec.verify_published(store, &d.parent)?;
    finish(store, &rec, key, intent, None, true)
        .context("RESULT_UNKNOWN 文件已写出，但未能记下结果。请到资料库核对，不要重复导出")
}

// Recovery is read-only outside the library. Never resume a write, guess ownership,
// adopt the destination by name alone, or discard files in an unverified directory.
pub(crate) fn resolve(
    store: &Store,
    id: &str,
    parent: Option<&Path>,
    key: &str,
    intent: &str,
) -> Result<Value> {
    let (old_key, old_intent, raw): (String, String, String) = store
        .conn
        .query_row(
            "SELECT key,intent,body FROM pending_publications WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .context("NOT_FOUND 没有这条待核对记录")?;
    let rec = Record::decode(&raw)?;
    ensure!(id == rec.id, "BAD_RECEIPT 输出凭据不匹配");
    if let Some(folder) = parent {
        rec.verify_published(store, folder)?;
    }
    finish(
        store,
        &rec,
        &old_key,
        &old_intent,
        Some((key, intent)),
        parent.is_some(),
    )
}

fn finish(
    store: &Store,
    rec: &Record,
    old_key: &str,
    old_intent: &str,
    confirmation: Option<(&str, &str)>,
    verified: bool,
) -> Result<Value> {
    store.check()?;
    let tx = store.conn.unchecked_transaction()?;
    let rev = store.state.rev;
    let result = if verified {
        rec.summary.clone()
    } else {
        json!({"receiptId":rec.id,"abandoned":true})
    };
    if verified {
        tx.execute(
            "INSERT INTO exports VALUES(?1,?2,?3)",
            params![rec.id, old_intent, serde_json::to_string(&result)?],
        )?;
    }
    tx.execute(
        "INSERT INTO requests VALUES(?1,?2,?3,?4)",
        params![old_key, old_intent, rev, serde_json::to_string(&result)?],
    )?;
    let answer = if let Some((key, intent)) = confirmation {
        let answer = json!({"receiptId":rec.id,"verified":verified});
        tx.execute(
            "INSERT INTO requests VALUES(?1,?2,?3,?4)",
            params![key, intent, rev, serde_json::to_string(&answer)?],
        )?;
        answer
    } else {
        result
    };
    ensure!(
        tx.execute(
            "DELETE FROM pending_publications WHERE key=?1 AND id=?2",
            params![old_key, rec.id]
        )? == 1,
        "BAD_RECEIPT 找不到原始记录"
    );
    tx.commit()?;
    Ok(answer)
}
