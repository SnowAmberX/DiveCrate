use super::Field;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_FIELDS: usize = 2048;
const MAX_DEPTH: usize = 32;
const DECIMAL_PLACES: usize = 12;
const SCALE: i128 = 1_000_000_000_000;

#[derive(Deserialize)]
pub(super) struct Definition {
    title: Option<String>,
    title_zh: Option<String>,
    version: Option<String>,
    pub settings: Option<String>,
    #[serde(default)]
    pub stale: bool,
    options: Vec<Item>,
    pages: Option<Vec<Page>>,
    menu_owned: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Item {
    key: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    en: Option<Value>,
    zh: Option<Value>,
    #[serde(default)]
    default: Value,
    choices: Option<Vec<Value>>,
    min: Option<Value>,
    max: Option<Value>,
    step: Option<Value>,
}

#[derive(Deserialize)]
struct Page {
    en: Option<Value>,
    zh: Option<Value>,
    keys: Vec<String>,
}

impl Definition {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        check_depth(bytes)?;
        let definition: Self = serde_json::from_slice(bytes)
            .context("SETTINGS_DESCRIPTION_INVALID 描述不是受支持的 JSON 结构")?;
        ensure!(
            definition.options.len() <= MAX_FIELDS,
            "SETTINGS_LIMIT 设置描述超过 {MAX_FIELDS} 项"
        );
        if let Some(pages) = &definition.pages {
            let items = pages.iter().map(|page| page.keys.len()).sum::<usize>();
            ensure!(
                pages.len() <= MAX_FIELDS && items <= 4 * MAX_FIELDS,
                "SETTINGS_LIMIT 设置分组超过限额"
            );
        }
        Ok(definition)
    }

    pub fn title(&self, fallback: &str) -> String {
        self.title_zh
            .as_deref()
            .and_then(nonempty)
            .or_else(|| self.title.as_deref().and_then(nonempty))
            .unwrap_or(fallback)
            .to_owned()
    }

    pub fn valid_version(&self) -> Option<&str> {
        let version = self.version.as_deref()?;
        let (numbers, suffix) = version
            .split_once(['-', '+'])
            .map_or((version, None), |(numbers, suffix)| (numbers, Some(suffix)));
        if numeric_triplet(numbers)
            && suffix.is_none_or(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
            })
        {
            return Some(version);
        }
        // Some descriptors use the MOD slug followed by -1.2.3 or -v1.2.3.
        let (name, numbers) = version.rsplit_once('-')?;
        (name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && name.split('-').all(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
            && numeric_triplet(numbers.strip_prefix('v').unwrap_or(numbers)))
        .then_some(version)
    }

    pub fn fields(&self) -> Result<Vec<Field>> {
        let mut fields = Vec::with_capacity(self.options.len());
        let mut named = BTreeMap::new();
        let menu_owned: BTreeSet<_> = self
            .menu_owned
            .iter()
            .flatten()
            .map(String::as_str)
            .collect();
        ensure!(
            menu_owned.iter().all(|key| valid_name(key)),
            "SETTINGS_DESCRIPTION_INVALID menu_owned 含无法核对的键"
        );
        for (index, item) in self.options.iter().enumerate() {
            let is_layout = layout(&item.kind);
            let field_key = if let Some(key) = &item.key {
                ensure!(
                    valid_name(key),
                    "SETTINGS_DESCRIPTION_INVALID 描述含无效字段名称"
                );
                ensure!(
                    named.insert(key.as_str(), index).is_none(),
                    "SETTINGS_DUPLICATE_KEY 描述含重复字段键"
                );
                key.clone()
            } else {
                ensure!(is_layout, "SETTINGS_DESCRIPTION_INVALID 实际设置字段缺少键");
                format!("@layout:{index}")
            };
            let description = localized(item.zh.as_ref(), item.en.as_ref(), 1).map(str::to_owned);
            let label = localized(item.zh.as_ref(), item.en.as_ref(), 0)
                .unwrap_or(if is_layout { "" } else { &field_key })
                .to_owned();
            let kind_known = matches!(
                item.kind.as_str(),
                "toggle" | "choice" | "multi" | "slider" | "key"
            );
            let choices = item
                .choices
                .iter()
                .flatten()
                .map(choice_label)
                .collect::<Option<Vec<_>>>();
            let menu_lock = menu_owned.contains(field_key.as_str())
                || matches!(field_key.as_str(), "game_language" | "settings_version");
            let min = number(&item.min);
            let max = number(&item.max);
            let step = number(&item.step);
            let control_valid = match item.kind.as_str() {
                "slider" => {
                    Slider::parse(min.as_deref(), max.as_deref(), step.as_deref()).is_some()
                }
                "choice" | "multi" => choices
                    .as_ref()
                    .is_some_and(|labels| !labels.is_empty() && labels.len() <= MAX_FIELDS),
                _ => true,
            };
            let notice = if menu_lock {
                Some("此字段由 MOD 的其他菜单管理。".to_owned())
            } else if !is_layout && (!kind_known || !control_valid) {
                Some("此字段的控件或约束暂不支持。".to_owned())
            } else {
                None
            };
            let mut field = Field {
                key: field_key,
                label,
                kind: item.kind.clone(),
                value: String::new(),
                choices: choices.unwrap_or_default(),
                min,
                max,
                step,
                read_only: !kind_known || !control_valid || menu_lock,
                page: None,
                description,
                has_value: false,
                default_value: None,
                notice,
            };
            if kind_known && control_valid {
                field.default_value = default_value(&item.default)
                    .and_then(|default| normalize(&field, &default).ok());
            }
            fields.push(field);
        }
        let mut ordered = Vec::with_capacity(fields.len());
        let mut seen = BTreeSet::new();
        for page in self.pages.iter().flatten() {
            let page_label = localized(page.zh.as_ref(), page.en.as_ref(), 0).map(str::to_owned);
            for key in &page.keys {
                if let Some(&index) = named.get(key.as_str()).filter(|&&index| seen.insert(index)) {
                    fields[index].page = page_label.clone();
                    ordered.push(index);
                }
            }
        }
        ordered.extend((0..fields.len()).filter(|index| !seen.contains(index)));
        let mut slots = fields.into_iter().map(Some).collect::<Vec<_>>();
        Ok(ordered
            .into_iter()
            .map(|index| slots[index].take().expect("每个字段只收集一次"))
            .collect())
    }
}

fn numeric_triplet(value: &str) -> bool {
    let mut parts = value.split('.');
    parts.clone().count() == 3
        && parts.all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn check_depth(bytes: &[u8]) -> Result<()> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for &byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                depth += 1;
                ensure!(
                    depth <= MAX_DEPTH,
                    "SETTINGS_LIMIT 设置描述嵌套超过 {MAX_DEPTH} 层"
                );
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

pub(super) fn layout(kind: &str) -> bool {
    matches!(kind, "heading" | "text" | "gap")
}

fn nonempty(value: &str) -> Option<&str> {
    (!value.trim().is_empty()).then_some(value)
}

fn label_at(value: &Value, index: usize) -> Option<&str> {
    match value {
        Value::String(s) if index == 0 => nonempty(s),
        Value::Array(parts) => parts.get(index)?.as_str().and_then(nonempty),
        _ => None,
    }
}

fn localized<'a>(
    chinese: Option<&'a Value>,
    english: Option<&'a Value>,
    index: usize,
) -> Option<&'a str> {
    chinese
        .and_then(|value| label_at(value, index))
        .or_else(|| english.and_then(|value| label_at(value, index)))
}

fn choice_label(value: &Value) -> Option<String> {
    label_at(value, 1)
        .or_else(|| label_at(value, 0))
        .map(str::to_owned)
}

fn number(value: &Option<Value>) -> Option<String> {
    value.as_ref()?.as_number().map(ToString::to_string)
}

fn default_value(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Array(values) => values
            .iter()
            .map(|value| value.as_u64().map(|n| n.to_string()))
            .collect::<Option<Vec<_>>>()
            .map(|items| items.join(",")),
        _ => None,
    }
}

fn valid_input(value: &str) -> bool {
    value.len() <= 16 * 1024 && !value.chars().any(char::is_control)
}

pub(super) fn normalize(field: &Field, value: &str) -> Result<String> {
    ensure!(valid_input(value), "INVALID_SETTING 输入过长或包含控制字符");
    let value = value.trim();
    match field.kind.as_str() {
        "toggle" => {
            ensure!(
                matches!(value, "true" | "false"),
                "INVALID_SETTING 开关须为 true 或 false"
            );
            Ok(value.to_owned())
        }
        "choice" => Ok(option_number(value, field.choices.len())?.to_string()),
        "multi" => {
            if value.is_empty() {
                return Ok(String::new());
            }
            let indices = value
                .split(',')
                .map(|part| option_number(part.trim(), field.choices.len()))
                .collect::<Result<BTreeSet<_>>>()?;
            Ok(indices
                .into_iter()
                .map(|index| index.to_string())
                .collect::<Vec<_>>()
                .join(","))
        }
        "slider" => {
            let slider = Slider::parse(
                field.min.as_deref(),
                field.max.as_deref(),
                field.step.as_deref(),
            )
            .context("INVALID_SETTING 描述没有有效的滑块范围或步长")?;
            let target = decimal(value).context("INVALID_SETTING 滑块须为完整的十进制数")?;
            ensure!(
                slider.contains(target),
                "INVALID_SETTING 滑块值超出范围或未对齐步长"
            );
            Ok(decimal_text(target))
        }
        "key" => {
            let value = value.to_ascii_lowercase();
            ensure!(
                supported_key(&value),
                "INVALID_SETTING 不支持此游戏按键名称"
            );
            Ok(value)
        }
        _ => bail!("SETTINGS_READ_ONLY 该字段类型无法保存"),
    }
}

fn option_number(value: &str, count: usize) -> Result<usize> {
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        "INVALID_SETTING 选项须用从 1 开始的编号"
    );
    let index: usize = value
        .parse()
        .ok()
        .context("INVALID_SETTING 选项编号超出范围")?;
    ensure!(
        (1..=count).contains(&index),
        "INVALID_SETTING 选项编号超出范围"
    );
    Ok(index)
}

struct Slider {
    min: i128,
    max: i128,
    step: i128,
}

impl Slider {
    fn parse(min: Option<&str>, max: Option<&str>, step: Option<&str>) -> Option<Self> {
        let (min, max, step) = (decimal(min?)?, decimal(max?)?, decimal(step?)?);
        (min <= max && step > 0).then_some(Self { min, max, step })
    }

    fn contains(&self, value: i128) -> bool {
        (self.min..=self.max).contains(&value) && (value - self.min) % self.step == 0
    }
}

/// Return the adjacent valid setting, preserving the original spelling on a round trip.
pub fn step_slider(
    min: &str,
    max: &str,
    step: &str,
    current: &str,
    direction: i32,
    original: &str,
) -> Option<String> {
    if !matches!(direction, -1 | 1) || !valid_input(current) {
        return None;
    }
    let slider = Slider::parse(Some(min), Some(max), Some(step))?;
    let value = decimal(current.trim())?;
    let next = value + slider.step * i128::from(direction);
    if !slider.contains(value) || !slider.contains(next) {
        return None;
    }
    Some(
        if valid_input(original) && decimal(original.trim()) == Some(next) {
            original.to_owned()
        } else {
            decimal_text(next)
        },
    )
}

fn decimal(input: &str) -> Option<i128> {
    let (negative, digits) = input
        .strip_prefix('-')
        .map_or((false, input), |digits| (true, digits));
    let (whole, fraction) = digits
        .split_once('.')
        .map_or((digits, None), |(whole, fraction)| (whole, Some(fraction)));
    if whole.is_empty() || whole.len() > 12 || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut scaled = whole.parse::<i128>().ok()? * SCALE;
    if let Some(fraction) = fraction {
        if fraction.is_empty()
            || fraction.len() > DECIMAL_PLACES
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        scaled +=
            fraction.parse::<i128>().ok()? * 10_i128.pow((DECIMAL_PLACES - fraction.len()) as u32);
    }
    Some(if negative { -scaled } else { scaled })
}

fn decimal_text(value: i128) -> String {
    let absolute = value.abs();
    let whole = absolute / SCALE;
    let fraction = absolute % SCALE;
    let sign = if value < 0 { "-" } else { "" };
    if fraction == 0 {
        format!("{sign}{whole}")
    } else {
        let decimal = format!("{fraction:0DECIMAL_PLACES$}");
        format!("{sign}{whole}.{}", decimal.trim_end_matches('0'))
    }
}

fn supported_key(value: &str) -> bool {
    if value.is_empty()
        || (value.len() == 1 && value.bytes().all(|b| b.is_ascii_alphanumeric()))
        || value
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
    {
        return true;
    }
    if let Some(key) = value
        .strip_prefix("numpad ")
        .or_else(|| value.strip_prefix("num pad "))
    {
        return (key.len() == 1 && key.bytes().all(|b| b.is_ascii_digit()))
            || matches!(
                key,
                "add"
                    | "subtract"
                    | "multiply"
                    | "divide"
                    | "decimal"
                    | "enter"
                    | "plus"
                    | "minus"
                    | "period"
            );
    }
    matches!(
        value,
        "up" | "down"
            | "left"
            | "right"
            | "space"
            | "tab"
            | "enter"
            | "return"
            | "escape"
            | "backspace"
            | "insert"
            | "delete"
            | "home"
            | "end"
            | "page up"
            | "page down"
            | "left shift"
            | "right shift"
            | "left ctrl"
            | "right ctrl"
            | "left alt"
            | "right alt"
            | "left win"
            | "right win"
            | "caps lock"
            | "num lock"
            | "scroll lock"
            | "pause"
            | "print screen"
            | "menu"
            | "minus"
            | "equal"
            | "comma"
            | "period"
            | "slash"
            | "backslash"
            | "left bracket"
            | "right bracket"
            | "semicolon"
            | "apostrophe"
            | "grave"
            | "oem 102"
    )
}
