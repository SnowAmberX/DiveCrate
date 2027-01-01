use crate::picker::Kind;
use anyhow::Result;
use std::{collections::BTreeMap, path::PathBuf};

pub type Answers = BTreeMap<String, String>;

pub fn value<'a>(values: &'a Answers, key: &str) -> &'a str {
    values.get(key).map(String::as_str).unwrap_or_default()
}
pub fn marked(values: &Answers, key: &str) -> bool {
    value(values, key) == "1"
}
pub fn choice(values: &Answers, key: &str) -> Option<usize> {
    value(values, key).parse().ok()
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldKind {
    #[default]
    Note,
    Heading,
    Text,
    Check,
    Toggle,
    Choice,
    Folder,
}

#[derive(Clone, Default)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub note: String,
    pub kind: FieldKind,
    pub value: String,
    pub options: Vec<String>,
    pub enabled: bool,
    pub search: String,
    pub group_pos: i32,
    slider: Option<SliderDraft>,
}

#[derive(Clone)]
struct SliderDraft {
    bounds: [String; 3],
    original: String,
}

impl Field {
    pub fn note(text: impl Into<String>) -> Self {
        Self {
            note: text.into(),
            ..Self::default()
        }
    }
    pub fn heading(text: impl Into<String>) -> Self {
        Self {
            label: text.into(),
            kind: FieldKind::Heading,
            ..Self::default()
        }
    }
    pub fn input(
        key: impl Into<String>,
        label: impl Into<String>,
        initial: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            value: initial.into(),
            kind: FieldKind::Text,
            enabled: true,
            ..Self::default()
        }
    }
    pub fn check(key: impl Into<String>, label: impl Into<String>, initial: bool) -> Self {
        Self {
            kind: FieldKind::Check,
            ..Self::input(key, label, if initial { "1" } else { "0" })
        }
    }
    pub fn toggle(key: impl Into<String>, label: impl Into<String>, initial: Option<bool>) -> Self {
        Self {
            kind: FieldKind::Toggle,
            ..Self::input(
                key,
                label,
                match initial {
                    Some(true) => "0",
                    Some(false) => "1",
                    None => "-1",
                },
            )
        }
    }
    pub fn pick(
        key: impl Into<String>,
        label: impl Into<String>,
        options: Vec<String>,
        initial: Option<usize>,
    ) -> Self {
        Self {
            kind: FieldKind::Choice,
            options,
            ..Self::input(
                key,
                label,
                initial.map_or_else(|| "-1".into(), |i| i.to_string()),
            )
        }
    }
    pub fn folder(
        key: impl Into<String>,
        label: impl Into<String>,
        initial: impl Into<String>,
    ) -> Self {
        Self {
            kind: FieldKind::Folder,
            ..Self::input(key, label, initial)
        }
    }
    pub fn help(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }
    pub fn with_slider(mut self, bounds: [&str; 3]) -> Self {
        self.slider = Some(SliderDraft {
            bounds: bounds.map(str::to_owned),
            original: self.value.clone(),
        });
        self
    }
    pub fn steppable(&self) -> bool {
        self.slider.is_some()
    }
    pub fn step(&self, direction: i32) -> Option<String> {
        let slider = self.slider.as_ref()?;
        let [min, max, step] = &slider.bounds;
        if !self.enabled {
            return None;
        }
        divecrate::settings::step_slider(min, max, step, &self.value, direction, &slider.original)
    }
    pub fn step_buttons(&self) -> (bool, bool) {
        (self.step(-1).is_some(), self.step(1).is_some())
    }
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

#[derive(Clone)]
pub struct Shortcut {
    pub name: String,
    pub values: Answers,
    pub respond: bool,
}

impl Shortcut {
    pub fn action(name: &str, action: &str) -> Self {
        Self {
            name: name.into(),
            values: Answers::from([("form-action".into(), action.into())]),
            respond: true,
        }
    }
}

#[derive(Clone)]
pub struct Form {
    pub title: String,
    pub accept: String,
    pub cancel: String,
    pub warning: String,
    pub fields: Vec<Field>,
    pub shortcuts: Vec<Shortcut>,
    pub searchable: bool,
    pub query: String,
}

impl Form {
    pub fn new(title: impl Into<String>, accept: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            accept: accept.into(),
            cancel: "取消".into(),
            warning: String::new(),
            fields: Vec::new(),
            shortcuts: Vec::new(),
            searchable: false,
            query: String::new(),
        }
    }
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.fields.push(Field::note(text));
        self
    }
    pub fn field(mut self, field: Field) -> Self {
        self.fields.push(field);
        self
    }
    pub fn preserve(&mut self, current: &Answers) {
        for field in &mut self.fields {
            if field.enabled
                && let Some(value) = current.get(&field.key)
            {
                field.value.clone_from(value);
            }
        }
        if let Some(query) = current.get("form-query") {
            self.query.clone_from(query);
        }
    }

    pub fn visible_fields(&self) -> impl Iterator<Item = &Field> {
        let query = self.query.trim().to_lowercase();
        self.fields.iter().filter(move |field| {
            !self.searchable
                || query.is_empty()
                || field.search.is_empty()
                || query
                    .split_whitespace()
                    .all(|word| field.search.contains(word))
        })
    }
}

pub trait Dialogs {
    fn ask(&self, form: &Form) -> Result<Option<Answers>>;
    fn pick_paths(&self, kind: Kind, title: &str) -> Result<Vec<PathBuf>>;

    fn choose_path(&self, kind: Kind, title: &str) -> Result<Option<PathBuf>> {
        Ok(self.pick_paths(kind, title)?.into_iter().next())
    }

    fn confirm(
        &self,
        title: impl Into<String>,
        note: impl Into<String>,
        yes: impl Into<String>,
    ) -> Result<bool> {
        Ok(self.ask(&Form::new(title, yes).text(note))?.is_some())
    }

    fn message(&self, title: impl Into<String>, text: impl Into<String>) -> Result<()> {
        let mut form = Form::new(title, "返回").text(text);
        form.cancel.clear();
        self.ask(&form)?;
        Ok(())
    }

    fn validated(
        &self,
        mut form: Form,
        validate: impl Fn(&Answers) -> Result<()>,
    ) -> Result<Option<Answers>> {
        loop {
            let Some(answer) = self.ask(&form)? else {
                return Ok(None);
            };
            match validate(&answer) {
                Ok(()) => return Ok(Some(answer)),
                Err(error) => {
                    form.preserve(&answer);
                    form.warning = error.to_string();
                }
            }
        }
    }
}
