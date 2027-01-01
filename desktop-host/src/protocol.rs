use crate::picker::Kind;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{io::Write, path::PathBuf};

#[derive(Debug, Deserialize)]
#[serde(tag = "event", content = "args", rename_all = "kebab-case")]
pub enum Input {
    Action(String, String),
    ManagerCatalog((bool,)),
    PickProfile((String,)),
    PickMod((String,)),
    ToggleMod(String, bool),
    MoveMod(String, i32),
    ToggleOption(String, usize),
    PickVariant(String, usize, usize),
    ImportFiles((Vec<PathBuf>,)),
    FilterChanged(String, i32),
    SettingsFilter((String,)),
    SortChanged([(); 0]),
    FormChange(u64, String, String),
    FormStep(u64, String, i32),
    FormFilter(u64, String),
    FormShortcut(u64, usize),
    FormFolder(u64, String),
    FormFinish(u64, bool),
    Picked(PickResult),
    #[serde(alias = "close-window")]
    Shutdown([(); 0]),
}

impl Input {
    pub fn form_id(&self) -> Option<u64> {
        match self {
            Self::FormChange(id, ..)
            | Self::FormStep(id, ..)
            | Self::FormFilter(id, ..)
            | Self::FormShortcut(id, ..)
            | Self::FormFolder(id, ..)
            | Self::FormFinish(id, ..) => Some(*id),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum PickResult {
    Failed((Vec<PathBuf>, String)),
    Paths((Vec<PathBuf>,)),
}

#[derive(Default, Serialize)]
#[serde(transparent)]
pub struct StatePatch(Map<String, Value>);

impl StatePatch {
    pub fn set(&mut self, key: &str, value: impl Serialize) {
        self.0.insert(
            key.into(),
            serde_json::to_value(value).expect("desktop state must be JSON serializable"),
        );
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub fn send(self, output: &mut impl Write) -> anyhow::Result<()> {
        if !self.0.is_empty() {
            Output::State { data: self }.send(output)?;
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Output<'a> {
    State { data: StatePatch },
    Pick { kind: Kind, title: &'a str },
    Shutdown,
}

impl Output<'_> {
    pub fn send(&self, output: &mut impl Write) -> anyhow::Result<()> {
        serde_json::to_writer(&mut *output, self)?;
        output.write_all(b"\n")?;
        output.flush()?;
        Ok(())
    }
}
