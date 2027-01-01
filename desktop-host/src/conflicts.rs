use crate::{
    app::{App, Desktop},
    core::{complete, flag, num, rows, str_at},
    form::{Field, Form, Shortcut, value},
    presentation::display_text,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub fn overlap_count(analysis: &Value) -> u64 {
    rows(analysis, "findings")
        .iter()
        .filter(|f| str_at(f, "code") == "OVERLAP")
        .count() as u64
}

pub fn headline(finding: &Value) -> String {
    let pair = &finding["overlap"];
    let left = str_at(&pair["left"], "name");
    let right = str_at(&pair["right"], "name");
    if pair["left"]["modId"] == pair["right"]["modId"] {
        left.to_owned()
    } else {
        format!("{left} 与 {right}")
    }
}

pub fn details(finding: &Value) -> String {
    let pair = &finding["overlap"];
    let count = num(finding, "count");
    let problem = match str_at(finding, "code") {
        "OVERLAP" => format!(
            "两边都修改了 {count} 处资源。当前 {} 的加载优先级较高，实际效果由游戏决定。",
            str_at(&pair["right"], "name")
        ),
        "SAME_CONTENT" => format!("两边有 {count} 处相同内容，顺序变化通常不会改变这些内容。"),
        "CROSS_ARCHIVE" => {
            format!("两边在不同归档中使用了 {count} 个相同编号，无法单凭加载顺序判断游戏效果。")
        }
        _ => format!("这个 MOD 内有 {count} 处重复资源。"),
    };
    let options = option_notes(pair);
    if options.is_empty() {
        problem
    } else {
        format!("{problem}\n{options}")
    }
}

pub fn option_notes(pair: &Value) -> String {
    let mut lines = Vec::new();
    for side in [&pair["left"], &pair["right"]] {
        let options = rows(side, "options");
        if options.is_empty() {
            continue;
        }
        let options = options
            .iter()
            .map(|option| str_at(option, "name"))
            .collect::<Vec<_>>();
        lines.push(format!("{} · {}", str_at(side, "name"), options.join("、")));
    }
    lines.join("\n")
}

impl<U: Desktop> App<U> {
    pub fn show_conflicts(&mut self, mod_id: &str) -> Result<()> {
        self.refresh_analysis()?;
        self.data.conflict_focus = rows(&self.data.analysis, "findings")
            .iter()
            .filter(|finding| str_at(finding, "code") == "OVERLAP")
            .find(|finding| {
                mod_id.is_empty()
                    || finding["overlap"]["left"]["modId"] == mod_id
                    || finding["overlap"]["right"]["modId"] == mod_id
            })
            .map_or_else(String::new, |finding| {
                str_at(&finding["overlap"], "id").into()
            });
        self.open_check_page();
        Ok(())
    }

    fn conflict(&self, id: &str) -> Result<&Value> {
        rows(&self.data.analysis, "findings")
            .iter()
            .find(|finding| finding["overlap"]["id"] == id)
            .context("兼容性结果已经变化，请重新选择要处理的重叠项。")
    }

    pub fn review_conflict(&mut self, id: &str) -> Result<()> {
        self.reload()?;
        let finding = self.conflict(id)?.clone();
        let pair = &finding["overlap"];
        let mut form = Form::new(headline(&finding), "返回").text(details(&finding));
        form.cancel.clear();
        form.shortcuts.push(Shortcut::action(
            &format!("定位 {}", display_text(str_at(&pair["left"], "name"), 20)),
            "left",
        ));
        if pair["left"]["modId"] != pair["right"]["modId"] {
            form.shortcuts.push(Shortcut::action(
                &format!("定位 {}", display_text(str_at(&pair["right"], "name"), 20)),
                "right",
            ));
        }
        if let Some(answer) = self.ui.ask(&form)? {
            match value(&answer, "form-action") {
                side @ ("left" | "right") => self.focus_provider(&pair[side])?,
                _ => {}
            }
        }
        Ok(())
    }

    fn focus_provider(&mut self, provider: &Value) -> Result<()> {
        let id = str_at(provider, "modId");
        let current = self.data.find_mod(id)?;
        ensure!(
            current["selected"]["buildId"] == provider["buildId"],
            "这个 MOD 的版本已变化，请重新检查。"
        );
        if flag(provider, "loader") {
            return self.manage_loader();
        }
        self.data.page = "library".into();
        self.data.focus = id.into();
        self.data.conflict_options = rows(provider, "options")
            .iter()
            .filter_map(|option| {
                option["option"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
            })
            .collect();
        self.data.conflict_jump += 1;
        Ok(())
    }

    pub fn prefer_conflict(&mut self, argument: &str) -> Result<()> {
        let (id, preferred) = argument
            .split_once('/')
            .context("请重新选择要处理的重叠项。")?;
        self.reload()?;
        let finding = self.conflict(id)?;
        let pair = &finding["overlap"];
        ensure!(
            flag(pair, "canReorder"),
            "这一处不能通过调整两个普通 MOD 的顺序来处理。"
        );
        let left = str_at(&pair["left"], "modId");
        let right = str_at(&pair["right"], "modId");
        ensure!(
            preferred == left || preferred == right,
            "请选择参与这一项的 MOD。"
        );
        if pair["priorityModId"] == preferred {
            self.say("这个 MOD 已经排在后面。重叠仍需要在游戏里核对。", false);
            return Ok(());
        }
        let destination = if preferred == left { right } else { left }.to_owned();
        let winner = self.data.find_mod(preferred)?;
        let other = self.data.find_mod(&destination)?;
        ensure!(
            flag(winner, "enabled")
                && flag(other, "enabled")
                && !flag(winner, "loader")
                && !flag(other, "loader")
                && winner["rank"].is_u64()
                && other["rank"].is_u64(),
            "这两项的启用状态或位置已变化，请重新检查。"
        );
        let from_rank = num(winner, "rank");
        let to_rank = num(other, "rank");
        ensure!(from_rank < to_rank, "加载顺序已变化，请重新检查。");
        let next = self
            .data
            .mods()
            .iter()
            .filter(|item| item["rank"].is_u64() && num(item, "rank") > to_rank)
            .min_by_key(|item| num(item, "rank"))
            .map(|item| str_at(item, "id"));
        let affected = self
            .data
            .mods()
            .iter()
            .filter(|item| {
                flag(item, "enabled") && (from_rank + 1..to_rank).contains(&num(item, "rank"))
            })
            .collect::<Vec<_>>();
        let mut form = Form::new("调整重叠项的优先级", "确认并自动保存").text(format!(
            "将「{}」移到「{}」后面，提高它的加载优先级。涉及 {} 处重叠，实际效果仍由游戏决定。",
            str_at(winner, "name"),
            str_at(other, "name"),
            num(finding, "count")
        ));
        if !affected.is_empty() {
            form.fields.push(Field::heading("也会排在这些已启用项之后"));
            for item in affected {
                form.fields.push(Field::note(str_at(item, "name")));
            }
        }
        let input = json!({"profileId":self.data.active_id(),"edits":[{"kind":"move","modIds":[preferred],"before":next}]});
        let preview = self.core.call("previewEdits", input)?;
        let result = (|| {
            if self.ui.ask(&form)?.is_none() {
                return Ok(());
            }
            self.core.commit("commitEdits", &preview)?;
            self.done("加载顺序已自动保存 · 资源仍重叠，游戏效果待核对")
        })();
        complete(
            result,
            self.core.release(&[str_at(&preview, "previewRef").into()]),
        )?;
        self.data.conflict_focus = rows(&self.data.analysis, "findings")
            .iter()
            .find(|f| {
                f["overlap"]["left"]["modId"] == destination
                    && f["overlap"]["right"]["modId"] == preferred
                    && str_at(f, "code") == "OVERLAP"
            })
            .map_or_else(String::new, |f| str_at(&f["overlap"], "id").into());
        Ok(())
    }
}
