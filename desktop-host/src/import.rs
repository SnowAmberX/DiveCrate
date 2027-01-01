use crate::{
    app::{App, Desktop},
    core::{bytes, complete, flag, num, rows, short, str_at, strings},
    form::{Answers, Field, Form, choice, marked},
    picker::Kind,
};
use anyhow::{Context, Result, ensure};
use divecrate::model::Options;
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf};

fn loader_runtime_summary(status: &Value) -> Option<(&'static str, &'static str)> {
    Some(match str_at(status, "state") {
        "matched" => (
            "运行组件已匹配",
            "运行组件文件已匹配。实际效果仍需在游戏中核对。",
        ),
        "missing" => (
            "未找到运行组件",
            "两个位置都未找到运行组件。请按加载器作者说明核对安装。",
        ),
        "mismatch" => (
            "运行组件不匹配",
            "检测到不同的运行组件文件。请按加载器作者说明核对所需版本。",
        ),
        "mixed" => (
            "请核对两处运行组件",
            "两处运行组件的核对结果不同，无法判断游戏会使用哪一份。",
        ),
        "unverified" => (
            "无法核验运行组件",
            "无法核验本机运行组件。请按加载器作者说明核对版本与位置。",
        ),
        "manual" => ("请手动核对运行组件", "请按加载器作者说明手动核对运行组件。"),
        _ => return None,
    })
}

pub fn loader_runtime_note(status: &Value) -> Option<String> {
    let (_, summary) = loader_runtime_summary(status)?;
    let required = str_at(status, "requiredVersion");
    let mut lines = vec![summary.to_owned()];
    if !required.is_empty() {
        lines.insert(
            0,
            format!(
                "MDL3 {} · 需要运行组件 {required}",
                str_at(status, "loaderVersion")
            ),
        );
    }
    for location in rows(status, "locations") {
        let path = match str_at(location, "root") {
            "programData" => "%ProgramData%\\MDL3",
            "localAppData" => "%LocalAppData%\\MDL3",
            _ => continue,
        };
        let state = match str_at(location, "state") {
            "matched" => format!("匹配 {required}"),
            "missing" => "未找到".into(),
            "mismatch" => "文件不匹配".into(),
            _ => "无法核验".into(),
        };
        lines.push(format!("{path} · {state}"));
        match str_at(location, "legacyBridge") {
            "present" => lines.push("发现旧版 mdl_native_bridge.dll，供核对安装历史。".into()),
            "unverified" => lines.push("无法核验旧版 mdl_native_bridge.dll。".into()),
            _ => {}
        }
    }
    Some(lines.join("\n"))
}

pub fn option_name(option: &Value, fallback: usize) -> String {
    let name = str_at(option, "name");
    if name.is_empty() {
        format!("选项 {}", fallback + 1)
    } else {
        name.into()
    }
}

pub fn saved_options(item: &Value) -> Result<Options> {
    Ok(serde_json::from_value(item["selected"]["options"].clone())?)
}

fn choice_fields(item: &Value, picks: &Options) -> Vec<Field> {
    rows(item, "options")
        .iter()
        .enumerate()
        .flat_map(|(i, o)| {
            let name = option_name(o, i);
            let mut fields = vec![
                Field::check(format!("opt-{i}"), &name, picks.enabled.contains(&i))
                    .help(str_at(o, "description")),
            ];
            if !rows(o, "children").is_empty() {
                fields.push(Field::pick(
                    format!("child-{i}"),
                    format!("{name} · 子项"),
                    rows(o, "children")
                        .iter()
                        .enumerate()
                        .map(|(n, c)| option_name(c, n))
                        .collect(),
                    picks.children.get(&i).copied(),
                ));
            }
            fields
        })
        .collect()
}

fn read_choices(item: &Value, answer: &Answers, require_files: bool) -> Result<Options> {
    let entries = rows(item, "options");
    let mut result = Options::default();
    for (i, opt) in entries.iter().enumerate() {
        let enabled = marked(answer, &format!("opt-{i}"));
        let children = rows(opt, "children");
        if let Some(child) = choice(answer, &format!("child-{i}")) {
            ensure!(child < children.len(), "请重新选择子项");
            result.children.insert(i, child);
        }
        if enabled {
            ensure!(
                children.is_empty() || result.children.contains_key(&i),
                "请为「{}」选择一个子项",
                option_name(opt, i)
            );
            result.enabled.insert(i);
        }
    }
    ensure!(
        !require_files || entries.is_empty() || !result.enabled.is_empty(),
        "请先选内容，或只收藏这个包"
    );
    Ok(result)
}

pub fn contents(stats: &Value) -> String {
    format!(
        "{} 组 · {} 个文件 · {}",
        num(stats, "groups"),
        num(stats, "files"),
        bytes(num(stats, "bytes"))
    )
}

fn difference(form: &mut Form, value: &Value) {
    if !value.is_object() {
        return;
    }
    form.fields.push(Field::note(format!(
        "可复用 {} 个文件 · 内容变化 {} 个 · 新增路径 {} 个 · 移除路径 {} 个",
        num(value, "reused"),
        rows(value, "changed").len(),
        rows(value, "added").len(),
        rows(value, "removed").len(),
    )));
    for key in ["changed", "added", "removed"] {
        if !rows(value, key).is_empty() {
            let title = match key {
                "added" => "新增",
                "removed" => "移除",
                _ => "内容变化",
            };
            form.fields.push(Field::note(format!(
                "{title}\n{}",
                strings(value, key).collect::<Vec<_>>().join("\n")
            )));
        }
    }
}

impl<U: Desktop> App<U> {
    pub fn pick_packages(&mut self, kind: Kind) -> Result<()> {
        let title = match kind {
            Kind::Folder => "选择解压后的 MOD 文件夹",
            _ => "选择 MOD 压缩包",
        };
        let paths = self.ui.pick_paths(kind, title)?;
        self.import_paths(paths)
    }

    pub fn import_paths(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        ensure!(self.data.bound(), "请先打开资料库");
        ensure!(paths.len() <= 100, "一次最多选择 100 个来源");
        let mut seen = HashSet::new();
        let mut imported = 0usize;
        let mut failed = 0usize;
        for path in paths.into_iter().filter(|path| seen.insert(path.clone())) {
            self.say("正在读取 MOD 文件…", false);
            self.publish();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            match self.with_source("package", &path, |app, source| app.inspect_package(source)) {
                Ok(true) => {
                    imported += 1;
                    self.data.page = "library".into();
                    self.data.reset += 1;
                    self.reload()?;
                    self.publish();
                }
                Ok(false) => {}
                Err(error) => {
                    failed += 1;
                    self.ui
                        .message("没有处理这个来源", format!("{name}\n{error}"))?;
                }
            }
        }
        self.say(
            format!("已处理 {imported} 份内容 · {failed} 个来源需要核对"),
            failed != 0,
        );
        Ok(())
    }

    fn inspect_package(&mut self, source: &str) -> Result<bool> {
        let candidates = self
            .core
            .call("discoverPackages", json!({"sourceRef":source}))?;
        let candidates = rows(&candidates, "candidates");
        match candidates {
            [] => return Ok(false),
            _ => {}
        }
        let index = if candidates.len() == 1 {
            0
        } else {
            let form = Form::new("选择要检查的包", "查看内容")
                .text("此来源有多份内容。先选择一份查看，包里的编辑器和脚本不会运行。")
                .field(Field::pick(
                    "package",
                    "成品包",
                    candidates
                        .iter()
                        .map(|v| str_at(v, "name").into())
                        .collect(),
                    None,
                ));
            let Some(answer) = self.ui.validated(form, |a| {
                ensure!(
                    choice(a, "package").is_some_and(|i| i < candidates.len()),
                    "请选一个包"
                );
                Ok(())
            })?
            else {
                return Ok(false);
            };
            choice(&answer, "package").unwrap()
        };
        let scan = self.core.call(
            "scanSources",
            json!({"sourceRef":candidates[index]["sourceRef"]}),
        )?;
        let result = self.import_scan(&scan);
        complete(
            result,
            self.core.release(&[str_at(&scan, "scanRef").into()]),
        )
    }

    fn import_scan(&mut self, scan: &Value) -> Result<bool> {
        let matched = !scan["matched"].is_null();
        let duplicate = flag(scan, "duplicate");
        let loader = flag(scan, "loader");
        let mut details = Form::new("检查导入内容", "检查选中的文件")
            .field(Field::heading(str_at(scan, "name")))
            .text(contents(&scan["summary"]))
            .text(str_at(scan, "description"));
        if loader {
            let release = &scan["loaderRelease"];
            details.fields.push(Field::note(format!(
                "已核验 MDL3 {} · Data Hub {} · 所需运行组件 {}。收藏后可在左栏管理，所有预设共用。",
                str_at(release, "version"),
                str_at(release, "dataHubVersion"),
                str_at(release, "runtimeVersion")
            )));
        }
        for warning in strings(scan, "warnings") {
            details.fields.push(Field::note(warning));
        }
        let mut independent = false;
        if matched && !duplicate {
            let mut review = details.clone();
            review.accept = "继续".into();
            review.fields.push(Field::note(
                "同一作品已有其他版本。收藏新版本会保留正在使用的版本和选择。",
            ));
            difference(&mut review, &scan["difference"]);
            if !loader {
                review.fields.push(Field::check(
                    "independent",
                    "这是另一个作品，单独收藏",
                    false,
                ));
            }
            let Some(response) = self.ui.ask(&review)? else {
                return Ok(false);
            };
            independent = !loader && marked(&response, "independent");
        }
        if duplicate {
            let mut form = details;
            form.accept = "核对已有内容".into();
            form.fields.push(Field::note(
                "相同内容已在资料库。现有开关、版本和可选内容会保持原样。若之前没有保存设置说明，这次会补上包里的说明。",
            ));
            if self.ui.ask(&form)?.is_none() {
                return Ok(false);
            }
            let preview = self.core.call(
                "previewImport",
                json!({
                    "scanRef":scan["scanRef"],
                    "choice":{"options":Options::default(),"enable":false,"independent":false},
                }),
            )?;
            let reply = self.core.commit("commitImport", &preview)?;
            self.data.focus = str_at(&reply, "modId").into();
            return Ok(true);
        }
        let can_use_choices = !matched || independent;
        let mut picks = Options::default();
        let mut enable = false;
        if can_use_choices {
            if !loader {
                details.fields.push(Field::check(
                    "enable",
                    format!("在「{}」中启用", str_at(self.data.active(), "name")),
                    rows(scan, "options").is_empty(),
                ));
            }
            if !rows(scan, "options").is_empty() {
                details
                    .fields
                    .push(Field::heading("可选内容 · 所有预设共用"));
                details.fields.extend(choice_fields(scan, &picks));
            }
            loop {
                let Some(answer) = self.ui.validated(details.clone(), |a| {
                    read_choices(scan, a, marked(a, "enable")).map(|_| ())
                })?
                else {
                    return Ok(false);
                };
                picks = read_choices(scan, &answer, marked(&answer, "enable"))?;
                enable = !loader && marked(&answer, "enable");
                details.preserve(&answer);
                let stats = self.core.call(
                    "getCandidateSummary",
                    json!({"scanRef":scan["scanRef"],"options":picks}),
                );
                match stats {
                    Ok(stats) => {
                        let note = format!(
                            "{}\n{}\n{}",
                            str_at(scan, "name"),
                            contents(&stats),
                            if enable {
                                "确认后加入当前预设并启用。原下载文件会保留。"
                            } else {
                                "确认后收藏这个版本。没有选择的内容也会留在版本记录中。"
                            },
                        );
                        let mut confirm = Form::new("确认入库", "确认入库").text(note);
                        confirm.cancel = "返回选项".into();
                        if self.ui.ask(&confirm)?.is_some() {
                            break;
                        }
                    }
                    Err(error) => {
                        details.warning = error.to_string();
                    }
                }
            }
        } else if !self.ui.confirm(
            "收藏另一版本",
            "会保留各预设的开关、顺序和正在使用的版本。",
            "收藏版本",
        )? {
            return Ok(false);
        }
        let preview = self.core.call(
            "previewImport",
            json!({
                "scanRef":scan["scanRef"],
                "choice":{"options":picks,"enable":enable,"independent":independent},
            }),
        )?;
        let reply = self.core.commit("commitImport", &preview)?;
        self.data.focus = str_at(&reply, "modId").into();
        Ok(true)
    }

    pub fn adjust_choice(&mut self, id: &str, index: usize, child: Option<usize>) -> Result<()> {
        let item = self.data.find_mod(id)?.clone();
        let option = rows(&item, "options")
            .get(index)
            .context("找不到这个选项")?;
        let variants = rows(option, "children");
        let mut picks = saved_options(&item)?;
        if let Some(child) = child {
            ensure!(child < variants.len(), "找不到这个子项");
            picks.children.insert(index, child);
        } else if !picks.enabled.remove(&index) {
            if !variants.is_empty() && !picks.children.contains_key(&index) {
                let form = Form::new("请选择子项", "开启并保存").field(Field::pick(
                    "child",
                    option_name(option, index),
                    variants
                        .iter()
                        .enumerate()
                        .map(|(n, v)| option_name(v, n))
                        .collect(),
                    None,
                ));
                let Some(response) = self.ui.validated(form, |a| {
                    ensure!(
                        choice(a, "child").is_some_and(|i| i < variants.len()),
                        "请先选择一个子项"
                    );
                    Ok(())
                })?
                else {
                    return Ok(());
                };
                picks
                    .children
                    .insert(index, choice(&response, "child").unwrap());
            }
            picks.enabled.insert(index);
        }
        let request =
            json!({"modId":id,"selection":{"buildId":item["selected"]["buildId"],"options":picks}});
        if self.auto_save(
            &format!("「{}」的可选内容", str_at(&item, "name")),
            |core| {
                let p = core.call("previewModSelection", request.clone())?;
                ensure!(!flag(&p, "versionChange"), "共用版本已经变化，请重新核对");
                core.commit("commitModSelection", &p)?;
                Ok(())
            },
        )? {
            self.done(
                "可选内容已保存，所有预设共用。还没改游戏文件，部署时才会更新已启用的 MOD。",
            )?;
        }
        Ok(())
    }

    pub fn versions(&mut self, id: &str) -> Result<()> {
        let item = self.data.find_mod(id)?.clone();
        let builds = rows(&item, "builds");
        let current = str_at(&item["selected"], "buildId");
        let mut form = Form::new("管理版本", "继续")
            .field(Field::pick(
                "build",
                "版本",
                builds
                    .iter()
                    .map(|b| {
                        format!(
                            "{} · {}{}",
                            str_at(b, "name"),
                            short(str_at(b, "digest")),
                            if b["id"] == current {
                                " · 正在使用"
                            } else {
                                ""
                            }
                        )
                    })
                    .collect(),
                builds.iter().position(|b| b["id"] == current),
            ))
            .field(Field::check("remove", "只移除所选版本的记录", false))
            .text("内容编号可以区分名称相同的版本。");
        for b in builds {
            for source in rows(b, "arsenalSources") {
                for line in crate::migration::arsenal_metadata(source) {
                    form.fields.push(Field::note(format!(
                        "{} · {line}",
                        short(str_at(b, "digest"))
                    )));
                }
            }
        }
        let Some(answer) = self.ui.validated(form, |a| {
            ensure!(
                choice(a, "build").is_some_and(|i| i < builds.len()),
                "请先选择一个版本"
            );
            Ok(())
        })?
        else {
            return Ok(());
        };
        let build = &builds[choice(&answer, "build").unwrap()];
        let bid = str_at(build, "id");
        if marked(&answer, "remove") {
            let plan = self
                .core
                .call("previewRemove", json!({"modId":id,"buildId":bid}))?;
            if self.ui.confirm(
                "移除这份版本记录？",
                format!(
                    "{} · {}\n原下载包、已导出的文件和库里的共享内容会保留。",
                    str_at(build, "name"),
                    short(str_at(build, "digest"))
                ),
                "确认移除",
            )? {
                self.core.commit("removeBuilds", &plan)?;
                self.done("已移除版本记录")?;
            } else {
                self.core.release(&[str_at(&plan, "previewRef").into()])?;
            }
            return Ok(());
        }
        if bid == current {
            self.say("正在使用这个版本", false);
            return Ok(());
        }
        let candidate = self
            .core
            .call("getBuild", json!({"modId":id,"buildId":bid}))?;
        let mut choose = Form::new("核对新版本", "查看受影响的预设")
            .field(Field::heading(str_at(&candidate, "name")))
            .text("选择这版要用的可选内容。切换后，各套预设的开关和顺序会保留。");
        difference(&mut choose, &candidate["difference"]);
        let mut suggestions = Answers::new();
        for s in rows(&candidate, "suggestions") {
            if let Some(i) = s["index"].as_u64() {
                suggestions.insert(format!("opt-{i}"), "1".into());
                choose.fields.push(Field::note(format!(
                    "建议：{} · {}",
                    str_at(s, "name"),
                    str_at(s, "reason")
                )));
            }
        }
        if !suggestions.is_empty() {
            choose.shortcuts.push(crate::form::Shortcut {
                name: "勾选建议项".into(),
                values: suggestions,
                respond: false,
            });
        }
        choose
            .fields
            .extend(choice_fields(&candidate, &Options::default()));
        let Some(answer) = self
            .ui
            .validated(choose, |a| read_choices(&candidate, a, true).map(|_| ()))?
        else {
            return Ok(());
        };
        let p = self.core.call("previewModSelection", json!({"modId":id,"selection":{"buildId":bid,"options":read_choices(&candidate,&answer,true)?}}))?;
        let impacts: Vec<_> = rows(&p, "impacts")
            .iter()
            .map(|impact| {
                format!(
                    "{} · {}",
                    str_at(impact, "name"),
                    if flag(impact, "enabled") {
                        "已启用"
                    } else {
                        "未启用"
                    }
                )
            })
            .collect();
        if self.ui.confirm(
            "切换共用版本？",
            format!(
                "使用这个 MOD 的预设会一起采用新版本。\n{}",
                impacts.join("\n")
            ),
            "切换版本",
        )? {
            self.core.commit("commitModSelection", &p)?;
            self.done("共用版本已保存。还没改游戏文件，部署时才会更新已启用的 MOD。")?;
        } else {
            self.core.release(&[str_at(&p, "previewRef").into()])?;
        }
        Ok(())
    }

    pub fn select_loader_tab(&mut self, tab: &str) -> Result<()> {
        let loader = self.data.sidebar_loader();
        match tab {
            "停用" if loader.is_some_and(|m| flag(m, "enabled")) => {
                self.commit_loader_selection(None, None)
            }
            "停用" => Ok(()),
            "MDL3" => {
                let item = loader.context("请先导入主加载器")?;
                if flag(item, "enabled") {
                    return Ok(());
                }
                let id = str_at(item, "id").to_owned();
                let mut options = saved_options(item)?;
                options.enabled.insert(0);
                self.commit_loader_selection(Some(&id), Some(options))?;
                let diagnostic = self.ui.loader_runtime(&mut self.core, Some(&id));
                if let Some((summary, _)) = loader_runtime_summary(&diagnostic) {
                    self.say(
                        format!("已启用 MDL3 · {summary} · 详见兼容性检查"),
                        str_at(&diagnostic, "state") != "matched",
                    );
                }
                Ok(())
            }
            _ => anyhow::bail!("无法识别的主加载器选项"),
        }
    }

    fn confirm_disable_loader(&mut self) -> Result<()> {
        if !self
            .ui
            .confirm("停用主加载器？", "各预设将共用停用状态。", "停用")?
        {
            return Ok(());
        }
        self.commit_loader_selection(None, None)
    }

    pub fn manage_loader(&mut self) -> Result<()> {
        let items: Vec<_> = self
            .data
            .mods()
            .iter()
            .filter(|m| flag(m, "loader"))
            .cloned()
            .collect();
        if items.is_empty() {
            if self.ui.confirm(
                "导入主加载器",
                "只有已核实的主加载器会进入这里。也可以拖入解压后的文件夹。",
                "选择压缩包",
            )? {
                self.pick_packages(Kind::Packages)?;
            }
            return Ok(());
        }
        let names = std::iter::once("不使用主加载器".into())
            .chain(items.iter().map(|m| str_at(m, "name").into()))
            .collect();
        let current = items
            .iter()
            .position(|m| flag(m, "enabled"))
            .map_or(0, |i| i + 1);
        let form = Form::new("管理主加载器", "核对选择")
            .text("所有预设共用这一项。启用 MOD 时才会把对应的加载器文件加入导出。")
            .field(Field::pick("loader", "共享主加载器", names, Some(current)));
        let Some(answer) = self.ui.validated(form, |a| {
            ensure!(
                choice(a, "loader").is_some_and(|i| i <= items.len()),
                "请选择一个加载器或停用"
            );
            Ok(())
        })?
        else {
            return Ok(());
        };
        let selected = choice(&answer, "loader").unwrap();
        if selected == 0 {
            self.confirm_disable_loader()
        } else {
            let item = &items[selected - 1];
            self.confirm_loader(item, &saved_options(item)?).map(|_| ())
        }
    }

    pub fn confirm_loader(&mut self, item: &Value, options: &Options) -> Result<bool> {
        let mut form = Form::new("核对主加载器", "应用到所有预设")
            .text("选定后由所有预设共用。请保持主项开启。");
        let id = str_at(item, "id");
        self.say("正在核对 MDL3 运行组件…", false);
        self.publish();
        let diagnostic = self.ui.loader_runtime(&mut self.core, Some(id));
        if let Some(note) = loader_runtime_note(&diagnostic) {
            form.fields.push(Field::note(note));
        }
        form.fields.extend(choice_fields(item, options));
        let Some(response) = self.ui.validated(form, |answer| {
            ensure!(
                read_choices(item, answer, true)?.enabled.contains(&0),
                "请开启主加载器的主项"
            );
            Ok(())
        })?
        else {
            return Ok(false);
        };
        self.commit_loader_selection(Some(id), Some(read_choices(item, &response, true)?))?;
        Ok(true)
    }

    fn commit_loader_selection(
        &mut self,
        mod_id: Option<&str>,
        options: Option<Options>,
    ) -> Result<()> {
        let p = self
            .core
            .call("previewLoader", json!({"modId":mod_id,"options":options}))?;
        self.core.commit("commitLoader", &p)?;
        self.done(if mod_id.is_none() {
            "已关闭主加载器"
        } else {
            "主加载器已更新，由所有预设共用"
        })
    }
}
