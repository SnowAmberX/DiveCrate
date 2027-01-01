const roaming = String.raw`C:\Users\示例用户\AppData\Roaming\Arrowhead\Helldivers2`;
const proton = '/home/demo/.local/share/Steam/steamapps/compatdata/553850/pfx/drive_c/users/steamuser/AppData/Roaming/Arrowhead/Helldivers2';
const manual = String.raw`D:\DiveCrate 示例\MOD 设置`;
const copies = String.raw`D:\DiveCrate 示例\设置副本`;

const scenarios = [
    ['live', '本机设置 · 可直接保存'],
    ['candidates', '找到多个设置目录'],
    ['missing', '未找到设置目录'],
    ['empty', '目录没有设置'],
    ['read-error', '设置读取出错'],
    ['manual', '手动读取 · 只允许另存副本'],
    ['save-error', '保存中断 · 保留输入内容'],
    ['save-cleanup', '保存成功 · 备份待核对'],
    ['recover-complete', '核对 · 现值完整但与备份不同'],
    ['recover-incomplete', '核对 · 无法读取完整现值'],
    ['recover-replaced', '核对 · 设置被替换且完整'],
    ['recover-replaced-incomplete', '核对 · 设置被替换且不完整'],
    ['recover-ok', '核对 · 保存记录一致'],
    ['recover-cleanup', '核对 · 备份无法清理'],
];

function card(title, body, label = '', command = '', argument = '', secondary = '', secondary_command = '') {
    return { title, body, label, command, argument, secondary, secondary_command, secondary_argument: '', show_volume: false };
}

function field(kind, values) {
    return {
        kind, key: '', label: '', note: '', text: '', checked: false, choices: [], index: -1, editable: false,
        group_pos: 0, steppable: false, can_decrease: false, can_increase: false, ...values,
    };
}
const heading = label => field('heading', { label });
const note = content => field('note', { note: content });
const choice = (key, label, choices, index, help = '') => field('choice', { key, label, choices, index, note: help, editable: true });
const toggle = (key, label, index, help) => field('toggle', { key, label, index, note: help, editable: true });
const check = (key, label, checked, group_pos) => field('check', { key, label, checked, group_pos, editable: true });
const input = (key, label, text, help) => field('text', { key, label, text, note: help, editable: true });
const slider = (key, label, text, help) => ({ ...input(key, label, text, help), steppable: true });
const locked = (label, value, help) => field('note', {
    label, note: `${label} · 只读  ${value}\n${help}`,
});

const panels = [
    {
        id: 'hud', title: '全息作战界面', mod: '全息作战界面', enabled: true,
        fields: [
            heading('地图标记'),
            note('选择在地图上同时显示的标记类型。'),
            check('markers-objective', '任务目标', true, 1),
            check('markers-supply', '补给箱', true, 2),
            check('markers-alert', '特殊警报', false, 3),
            heading('大小与位置'),
            input('squad-label', '队伍标签', 'DIVE-04', '在队友列表上方显示这段文字。'),
            slider('hud-scale', '界面缩放', '1.0', '调整界面元素的大小。\n0.5 – 2.0 · 步长 0.1'),
            heading('战斗显示'),
            toggle('hit-feed', '显示命中提示', 0, '命中目标后显示短提示。'),
            toggle('interaction-hint', '交互引导', -1, '尚未保存，也没有默认值。'),
            choice('palette', '提示配色', ['琥珀黄', '冷白', '蓝绿'], 0, '更改任务与物资标记的强调色。'),
            locked('设置格式版本', '1.2', '由 MOD 写入，用于判断配置兼容性。'),
        ],
    },
    {
        id: 'night', title: '夜间能见度', mod: '夜间能见度', enabled: true,
        fields: [
            choice('contrast', '对比度预设', ['柔和', '标准', '高对比'], 1, '控制暗部和远景的对比度。'),
            slider('night-gamma', '暗处补偿', '0.8', '0.5 – 1.5 · 步长 0.1'),
        ],
    },
    {
        id: 'radio', title: '撤离广播 · 简体中文', mod: '撤离广播 · 简体中文', enabled: false,
        fields: [
            locked('配音版本', '2.1.0', '版本由语音包确定。'),
            locked('广播语言', '简体中文', '本设置由当前安装的语音包生成。'),
        ],
    },
];
const limits = { 'hud-scale': ['0.5', '2.0', '0.1'], 'night-gamma': ['0.5', '1.5', '0.1'] };
const places = 12;
const scale = 10n ** BigInt(places);
function decimal(value) {
    const parts = /^(-?)([0-9]{1,12})(?:\.([0-9]{1,12}))?$/.exec(value);
    if (!parts) return null;
    const [, sign, whole, fraction = ''] = parts;
    const magnitude = BigInt(whole) * scale + BigInt(fraction.padEnd(places, '0'));
    return sign ? -magnitude : magnitude;
}
function decimalText(value) {
    const absolute = value < 0n ? -value : value;
    const fraction = String(absolute % scale).padStart(places, '0').replace(/0+$/, '');
    return `${value < 0n ? '-' : ''}${absolute / scale}${fraction ? '.' + fraction : ''}`;
}
function sliderDraft(row) {
    const bounds = limits[row.key];
    if (!row.steppable || !bounds || row.text.length > 16 * 1024 || /\p{Cc}/u.test(row.text)) return null;
    const [min, max, step] = bounds.map(decimal);
    const current = decimal(row.text.trim());
    if (current === null || current < min || current > max || (current - min) % step !== 0n) return null;
    return { min, max, step, current };
}
function stepButtons(row) {
    const draft = sliderDraft(row);
    return {
        can_decrease: !!draft && draft.current - draft.step >= draft.min,
        can_increase: !!draft && draft.current + draft.step <= draft.max,
    };
}
const panelById = id => panels.find(panel => panel.id === id);
const words = query => query.trim().toLowerCase().split(/\s+/).filter(Boolean);
const fieldTerms = row => [row.key, row.label, row.note, ...row.choices].join(' ').toLowerCase();
const matches = (terms, query) => words(query).every(word => terms.includes(word));
const valuesOf = row => JSON.stringify([row.text, row.checked, row.index]);

export function createSettingsPreview(enabledInLibrary = id => panelById(id).enabled) {
    let scene = 'live';
    let selectedPath = manual;
    let form = null;
    let recoveryDone = false;
    const saved = new Map();
    const isManual = () => scene === 'manual';
    const isReadable = () => !['candidates', 'missing', 'empty', 'read-error'].includes(scene);
    const isPending = panel => panel.id === 'night' && !isManual() && !recoveryDone;
    const setStatus = (w, message, issue = false) => {
        w.status = `实时预览 · 示例数据 · ${message}`;
        w.issue = issue;
    };

    function show(w) {
        const query = w.settings_query ?? '';
        const path = isManual() ? selectedPath : roaming;
        const summaries = {
            candidates: '找到多个设置位置，请选择你游玩时使用的位置。',
            missing: '未找到常用设置目录。请先在游戏里运行会生成设置的 MOD，再刷新。',
            empty: `${path}\n找不到 MOD 设置。请先在游戏里运行会生成设置的 MOD，再刷新。`,
            'read-error': `${path}\n未能读取设置 · 找到的设置文件无法与描述文件配对。`,
        };
        const body = summaries[scene] ??
            `${path}\n已读取 ${panels.length} 份设置。${isManual() ? '修改可以另存为副本。' : '授权后可直接保存。游戏需关闭。'}`;
        const cards = [card('读取 MOD 设置', body, '刷新设置', 'settings-refresh', '', '手动选择目录', 'settings-root')];
        if (scene === 'candidates') {
            for (const [index, path] of [roaming, proton].entries()) {
                cards.push(card('检测到设置目录', path, '读取此目录', 'settings-candidate', String(index)));
            }
        }
        const matching = panels.filter(panel => {
            const name = `${panel.title} ${panel.mod} ${panel.id}`.toLowerCase();
            return matches(name, query) || panel.fields.some(row => matches(`${name} ${fieldTerms(row)}`, query));
        });
        if (isReadable()) {
            for (const panel of matching) {
                const count = panel.fields.filter(row => row.key || row.kind === 'note' && row.label).length;
                const editable = panel.fields.filter(row => row.editable).length;
                const summary = `${count} 项设置 · ${editable} 项可调整`;
                const pending = isPending(panel);
                cards.push(card(panel.title, pending ? `上次保存需要核对\n${summary}` : `本机设置 · ${summary}`,
                    pending ? '核对上次保存' : '查看设置', 'settings-panel', `${panel.id}\n${query}`));
            }
        }
        for (const panel of matching) {
            const enabled = enabledInLibrary(panel.id);
            if (enabled === null) continue;
            cards.push(card(panel.title, `${panel.mod} · 当前${enabled ? '已' : '未'}启用\n包内默认设置，只读预览`,
                '查看默认设置', 'settings-preview', `${panel.id}/0\n${query}`));
        }
        if (!matching.length && words(query).length) {
            cards.push(card('没有匹配的设置', '试试 MOD 名称、项目名称或说明中的词。'));
        }
        cards.push(card('设置预览场景', '查看设置目录、保存和恢复的不同结果。', '切换预览场景', 'settings-demo'));
        w.tool_cards = cards;
    }

    function paintRows(w) {
        let position = 0;
        const selected = form.fields.flatMap(row => {
            if (row.group_pos <= 1) position = 0;
            if (form.search && (row.key || row.label) && !matches(fieldTerms(row), form.query)) return [];
            return [{ ...row, ...stepButtons(row), group_pos: row.group_pos > 0 ? ++position : 0 }];
        });
        w.form_rows = selected;
    }

    function updateRow(w, row) {
        const model = w.form_rows;
        const index = model.findIndex(item => item.key === row.key);
        if (index >= 0) {
            model[index] = { ...row, ...stepButtons(row), group_pos: model[index].group_pos };
        }
    }

    function clearWarning(w) {
        if (form.warning) {
            form.warning = '';
            w.dialog_warning = '';
        }
    }

    function paint(w) {
        Object.assign(w, {
            dialog_title: form?.title ?? '', dialog_accept: form?.acceptLabel ?? '',
            dialog_cancel: form?.cancelLabel ?? '', dialog_warning: form?.warning ?? '',
            form_query: form?.query ?? '', form_searchable: form?.search ?? false,
            form_shortcuts: form?.shortcuts?.map(item => item.label) ?? [],
        });
        if (form) paintRows(w);
        else w.form_rows = [];
        w.dialog = form ? 'form' : '';
    }

    function present(w, spec) {
        form = spec;
        paint(w);
    }

    function message(w, title, body, back = dismiss) {
        present(w, { title, fields: [note(body)], acceptLabel: '返回', accept: back });
    }

    function dismiss(w) {
        present(w, null);
        show(w);
    }

    function confirm(w, title, body, acceptLabel, accept, cancel = dismiss) {
        present(w, { title, fields: [note(body)], acceptLabel, accept, cancelLabel: '取消', cancel });
    }

    function chooseFolder(w, title, path, accept, cancel = dismiss) {
        const chooser = {
            title, acceptLabel: '确认选择', cancelLabel: '取消', cancel, folderPath: path,
            fields: [field('folder', { key: 'directory', label: '文件夹', editable: true, note: '预览使用内置示例目录。' })],
            accept(next) {
                const selected = chooser.fields[0].text;
                if (selected) accept(next, selected);
                else {
                    chooser.warning = '请先选择一个文件夹。';
                    next.dialog_warning = chooser.warning;
                }
            },
        };
        present(w, chooser);
    }

    function openEditor(w, panel, query, defaults) {
        const current = defaults ? panel.fields : saved.get(panel.id) ?? panel.fields;
        const fields = current.map(row => {
            if (!defaults || !row.editable) return { ...row };
            let value = row.text;
            if (row.kind === 'choice') value = row.choices[row.index];
            if (row.kind === 'toggle') value = row.index === 0 ? '开' : row.index === 1 ? '关' : '未设置';
            if (row.kind === 'check') value = row.checked ? '启用' : '未启用';
            return locked(row.label, value, row.note || '来自 MOD 包。');
        });
        if (defaults) fields.unshift(note('来自 MOD 包。显示作者提供的默认值，实际设置由游戏生成。'));
        const editable = fields.filter(row => row.editable);
        const original = new Map(editable.map(row => [row.key, { ...row }]));
        const editor = {
            title: panel.title, fields, search: true, original,
            query: words(query).filter(word => fields.some(row => fieldTerms(row).includes(word))).join(' '),
            acceptLabel: !editable.length ? '返回' : isManual() ? '另存设置副本' : '保存更改',
            cancelLabel: editable.length ? '取消' : '',
            accept: next => editable.length ? save(next, isManual()) : dismiss(next),
            shortcuts: editable.length && !isManual() ? [{ label: '另存副本', run: next => save(next, true) }] : [],
        };
        if (!editable.length && !defaults) fields.unshift(note('这份设置由 MOD 维护，当前可查看。'));
        if (!fields.some(row => row.label && matches(fieldTerms(row), editor.query))) editor.query = '';
        const back = next => present(next, editor);

        function save(next, copy) {
            const changed = editable.filter(row => valuesOf(original.get(row.key)) !== valuesOf(row));
            if (!changed.length) {
                dismiss(next);
                setStatus(next, '设置没有变化');
                return;
            }
            const invalid = changed.find(row => row.steppable && !sliderDraft(row));
            if (invalid) {
                const [min, max, step] = limits[invalid.key];
                editor.warning = `「${invalid.label}」请输入 ${min} 至 ${max} 的数值，步长 ${step}。`;
                back(next);
                return;
            }
            const count = new Set(changed.map(row => row.key.startsWith('markers-') ? 'markers' : row.key)).size;
            function saveCopy(copyWindow) {
                chooseFolder(copyWindow, '选择与游戏和原设置分开的保存位置', copies, (out, path) => {
                    message(out, '已另存设置副本', `调整 ${count} 项 · 原设置保持原状\n${path}\\${panel.id}_settings.txt`);
                    setStatus(out, '设置副本已保存');
                }, back);
            }
            if (copy) {
                saveCopy(next);
                return;
            }
            confirm(next, '保存到游戏设置？',
                `${roaming}\\${panel.id}_settings.txt\n仅在游戏关闭时保存更改。写前备份放在当前资料库，设置无需重新部署。`,
                '确认保存', out => {
                    if (scene === 'save-error') {
                        present(out, {
                            title: '原设置未确认保存', acceptLabel: '返回编辑', cancelLabel: '取消', accept: back,
                            fields: [note('这次编辑需要核对。原件与备份均保留。\n已经输入的内容仍在。可以返回重试，或保存一份独立副本。')],
                            shortcuts: [{ label: '另存副本', run: saveCopy }],
                        });
                        return;
                    }
                    saved.set(panel.id, fields.map(row => ({ ...row })));
                    dismiss(out);
                    const cleanup = scene === 'save-cleanup';
                    setStatus(out, cleanup ? 'MOD 设置已保存 · 写前备份仍需核对' : 'MOD 设置已保存 · 下次游戏加载时读取', cleanup);
                }, back);
        }
        present(w, editor);
    }

    function openRecovery(w, panel) {
        const conclude = (next, status, issue = false) => {
            recoveryDone = true;
            dismiss(next);
            setStatus(next, status, issue);
        };
        confirm(w, '核对上次设置保存',
            `${roaming}\\${panel.id}_settings.txt\n请先关闭游戏。核对现值与本地备份，遇到外改会先展示差异。`,
            '核对设置', next => {
                if (scene === 'recover-ok') return conclude(next, '设置保存记录已核对');
                if (scene === 'recover-cleanup') return conclude(next, '设置结果已核对 · 有备份无法安全清理，已保留', true);
                const incomplete = scene.endsWith('incomplete');
                const replaced = scene.startsWith('recover-replaced');
                const description = incomplete
                    ? `${replaced ? '替换后的设置文件' : '现值'}不完整。请核对原设置和配对描述。当前文件和两份备份都会保留。`
                    : replaced
                        ? '当前设置文件已被替换。确认只结束上次保存记录。新文件和两份备份都会保留。'
                        : '当前值和两份备份不同。确认后会保留当前文件，并结束这次写入记录。';
                present(next, {
                    title: '核对变动的设置', acceptLabel: incomplete ? '返回' : '保留完整现值', cancelLabel: incomplete ? '' : '取消',
                    fields: [note(description), heading('暗处补偿'), note(`原值：0.8\n预期：1.0\n现值：${incomplete ? '无法核对' : '1.1'}`)],
                    accept: incomplete ? dismiss : out => conclude(out, '已保留当前设置。两份旧备份留在资料库。'),
                });
            });
    }

    function action(w, command, parameter = '') {
        if (command === 'settings-demo') {
            const select = choice('scene', '设置场景', scenarios.map(item => item[1]), scenarios.findIndex(item => item[0] === scene));
            present(w, {
                title: '切换预览场景', fields: [select], acceptLabel: '应用场景', cancelLabel: '取消',
                accept(next) {
                    scene = scenarios[select.index][0];
                    selectedPath = manual;
                    recoveryDone = false;
                    saved.clear();
                    next.settings_query = '';
                    dismiss(next);
                    setStatus(next, scenarios[select.index][1], scene === 'read-error');
                },
            });
        } else if (command === 'settings-refresh') {
            show(w);
            setStatus(w, scene === 'read-error' ? '未能读取 MOD 设置' : `识别到 ${isReadable() ? panels.length : 0} 份设置`, scene === 'read-error');
        } else if (command === 'settings-root' || command === 'settings-candidate') {
            const apply = (next, path) => {
                scene = 'manual';
                selectedPath = path;
                dismiss(next);
                setStatus(next, `识别到 ${panels.length} 份设置`);
            };
            if (command === 'settings-root') chooseFolder(w, '选择 MOD 设置目录，仅查看配对文件', manual, apply);
            else if (scene === 'candidates' && ['0', '1'].includes(parameter)) apply(w, [roaming, proton][Number(parameter)]);
        } else if (command === 'settings-panel' || command === 'settings-preview') {
            const [source, query = ''] = parameter.split('\n', 2);
            const panel = panelById(source.split('/')[0]);
            if (!panel) return false;
            if (command === 'settings-preview') openEditor(w, panel, query, true);
            else if (isReadable() && isPending(panel)) openRecovery(w, panel);
            else if (isReadable()) openEditor(w, panel, query, false);
        } else return false;
        return true;
    }

    return {
        show,
        action,
        change(w, key, value) {
            const row = form?.fields.find(item => item.key === key && item.editable);
            if (!row) return;
            if (row.kind === 'check') {
                row.checked = value === '1';
                updateRow(w, row);
            } else if (row.kind === 'toggle') {
                if (value !== '0' && value !== '1') return;
                row.index = Number(value);
                updateRow(w, row);
            } else if (row.kind === 'choice') {
                const index = Number(value);
                if (Number.isInteger(index) && index >= 0 && index < row.choices.length) {
                    row.index = index;
                    updateRow(w, row);
                }
            } else if (row.kind === 'text') {
                row.text = value;
                updateRow(w, row);
            }
            clearWarning(w);
        },
        step(w, key, direction) {
            if (direction !== -1 && direction !== 1) return;
            const row = form?.fields.find(item => item.key === key && item.editable);
            const draft = row && sliderDraft(row);
            if (!draft) return;
            const next = draft.current + BigInt(direction) * draft.step;
            if (next < draft.min || next > draft.max) return;
            const original = form.original.get(key);
            row.text = sliderDraft(original)?.current === next ? original.text : decimalText(next);
            updateRow(w, row);
            clearWarning(w);
        },
        filter(w, query) {
            if (!form?.search) return;
            form.query = query;
            w.form_query = query;
            paintRows(w);
        },
        shortcut(w, index) {
            form?.shortcuts?.[index]?.run(w);
        },
        finish(w, accepted) {
            if (!form) return;
            const finish = accepted ? form.accept : form.cancel;
            (finish ?? dismiss)(w);
        },
        restore(w) {
            if (w.dialog === 'form' && form) paint(w);
        },
        folder(w, key) {
            const row = form?.fields.find(item => item.key === key && item.kind === 'folder' && item.editable);
            if (!row || !form.folderPath) return;
            row.text = form.folderPath;
            form.warning = '';
            w.dialog_warning = '';
            paintRows(w);
        },
    };
}
