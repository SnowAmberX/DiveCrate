// Use the same ToolCard and FormRow shapes as screen.rs. All state lives in this process.
const game = 'E:\\SteamLibrary\\steamapps\\common\\HELLDIVERS 2';
const source = 'E:\\Arsenal\\hd2a_data.json';
const folder = 'E:\\DiveCrate\\Data';
const loaderName = 'Mod Data Loader 3.6';
const loaderId = 'loader:MDL3';
const defaultLoaderOptions = { main: false, addon: false };
const allLoaderOptions = { main: true, addon: true };
const demoReleaseVersion = {
    hud: { github: '1.2.2', nexus: '2.0.0' },
    radio: { github: '2.0.0', nexus: '2.1.0' },
    [loaderId]: { github: '3.6.0-dev.1', nexus: '3.6.0-dev.1' },
};
const loaderParts = [
    { key: 'main', name: 'MDL3 · 主项', note: '加载器的核心运行内容 · 2 个文件。' },
    { key: 'addon', name: 'Addon · Data Hub 0.7.5', note: '共用的附加数据模块 · 3 个文件。' },
];
const teamLoaders = ['Boot', 'Chef', 'Bingus', '停用'];
const teamSupport = { hud: ['Boot', 'Chef'], radio: ['Boot', 'Chef'], audio: ['Chef'] };
const teamNotice = '加载器分工使用预览数据，仅用于展示界面，不会部署、导出或启动游戏。';
const note = (note) => field('note', '', '', { note });
const heading = (label) => field('heading', '', label);
const field = (kind, key, label, extra = {}) => ({
    kind, key, label, text: '', note: '', checked: false, choices: [], index: -1, editable: !!key, ...extra,
});
const pick = (key, label, choices) => field('choice', key, label, { choices, index: 0 });
const check = (key, label, checked = true) => field('check', key, label, { checked });
const toggle = (key, label, enabled, note) => field('toggle', key, label, { index: enabled ? 0 : 1, note });
const input = (key, label, text = '') => field('text', key, label, { text });
const directory = (text = '') => field('folder', 'path', '文件夹', { text });
const card = (title, body, label = '', command = '', secondary = '', secondary_command = '', argument = '') => ({
    title, body, label, command, secondary, secondary_command, argument, secondary_argument: argument, show_volume: false,
    priority_name: '', overlap_count: 0,
});

function demoComparison(local, remote) {
    if (local === remote) return '公开版本与当前版本相同';
    if (!local) return '未填写本地版本，请自行核对';
    const numeric = /^v?(\d+)(?:\.(\d+))?(?:\.(\d+))?$/i;
    const a = numeric.exec(local);
    const b = numeric.exec(remote);
    if (!a || !b) return '版本号格式不同，需手动核对';
    for (let index = 1; index <= 3; index++) {
        const l = BigInt(a[index] ?? 0), r = BigInt(b[index] ?? 0);
        if (l < r) return '发现更新';
        if (l > r) return '当前版本高于查询到的版本';
    }
    return '公开版本与当前版本相同';
}

export function createScenes({ state, listMods, listPresets, profile, libraryView, setPage, publish }) {
    let w, form, timer;
    let checkPrerelease = true, checkStartup = true, autoDownload = false;
    const updateSources = new Map();
    const loaders = {
        library: { status: 'missing', options: defaultLoaderOptions, name: loaderName },
        empty: { status: 'missing', options: defaultLoaderOptions, name: loaderName },
    };
    let requiresLoader = false;
    let target = 'bound';
    let nextId = 1;
    const outputs = ['日常作战 · 独立导出', '全息作战界面 · 设置副本', '夜间任务 · 独立导出'];
    const name = id => listMods().find(m => m.id === id)?.name ?? '';
    const enabled = () => state.empty ? [] : profile().order.filter(id => !profile().paused.has(id));
    const overlap = () => enabled().filter(id => ['hud', 'night'].includes(id));
    const go = page => setPage(w, page);
    const refresh = () => { libraryView(w); go(state.page); };
    const signal = text => { w.status = '实时预览 · ' + text; };
    const selected = () => listMods().find(m => m.id === state.selected);
    const loader = () => loaders[state.empty ? 'empty' : 'library'];
    const loaderFileCount = ({ main, addon }) => (main ? 2 : 0) + (addon ? 3 : 0);
    const loaderFilesInPlan = () => !state.loaderTeam && enabled().length && loader().status === 'enabled'
        ? loaderFileCount(loader().options) : 0;
    const loaderPlanNote = count => note(loader().name + ' · 主加载器 · ' + count + ' 个文件');
    const chosenLoaderOptions = () => ({ main: value('loader-main'), addon: value('loader-addon') });
    const loaderFields = options => loaderParts.map(part => ({
        ...check('loader-' + part.key, part.name, options[part.key]), note: part.note,
    }));

    function cards(page) {
        if (page === 'check') {
            const list = [card('检查当前预设', w.active_name + ' · 已启用 ' + enabled().length + ' 个 MOD',
                '重新检查', 'analyze', enabled().length && state.problem !== 'blocked' ? '预览导出' : '', 'export')];
            if (state.problem === 'blocked') return [...list, card('当前不能导出', '请先处理下面标为「需处理」的项目。'),
                card('需处理', '缺少前置 · ' + loaderName, loader().status === 'missing' ? '导入主加载器' : '管理主加载器', 'loader')];
            if (!enabled().length) list.push(card('还没有可检查的清单', '启用 MOD 后可检查文件覆盖、缺失内容和前置。'));
            else if (overlap().length === 2) {
                const [a, b] = overlap().map(name);
                list.push({
                    ...card(a, name('hud') + ' · 任务标记、补给箱发光', '查看涉及项', 'review-conflict', '让左方优先', 'prefer-conflict'),
                    priority_name: b, overlap_count: 2,
                });
                list.push(card('请核对', '两份补丁还包含 3 处相同内容，顺序变化通常不会改变这些内容。'));
            } else list.push(card('检查结果', '暂未发现冲突，实际效果仍需在游戏中确认。'));
            return list;
        }
        if (page === 'migration') return [
            card('找到本机 Arsenal 数据', source, '迁入已发现的数据', 'arsenal-auto', '手选其他数据', 'arsenal-manual'),
            ...(state.empty ? [] : [card('边境巡逻', '迁入记录 · 3 个成员 · 2 个已启用', '查看对照', 'review-migration', '使用该预设', 'use-migrated-profile')]),
        ];
        if (page !== 'storage') return [];
        const targets = {
            bound: ['由 DiveCrate 管理 12 个游戏文件', '更换游戏目录', 'game-target', '清除部署', 'clear-deploy'],
            pending: ['上次部署需要核对。请完全关闭游戏。', '核对上次部署', 'recover-deploy'],
            adopted: ['已接续 Arsenal 部署。', '还原原文件', 'restore-arsenal'],
            restored: ['已还原原文件，请核对后交还管理。', '交还管理', 'handoff-arsenal'],
            cleared: ['没有已部署的文件。', '更换游戏目录', 'game-target', '解除关联', 'release-game-target'],
            unbound: ['选择 Steam 中《绝地潜兵 2》的安装位置。', '选择游戏目录', 'game-target'],
        };
        const location = state.empty ? 'unbound' : target;
        const [hint, ...buttons] = targets[location];
        return [
            { ...card('资料库存放位置', folder + '\n' + (state.empty ? '0 个 MOD · 0 个版本 · 0 B' : listMods().length + ' 个 MOD · 7 个版本 · 12.4 GB'),
                '打开其他资料库', 'change-library', '检查文件完整性', 'verify-library'), show_volume: true },
            card('游戏目录', (location === 'unbound' ? '' : game + '\n') + hint, ...buttons),
            ...(state.empty ? [] : outputs).map(title => card('需要核对 · ' + title, '原处临时名称 · ' + title + '.partial\n选择原上级目录只核对内容。',
                '核对原位置', 'verify-output', '停止核对', 'dismiss-output', title)),
            card('已有 Arsenal 部署？', '核对上次部署的来源并接续管理游戏中相符的文件。', '核对并接续', 'adopt-arsenal'),
            card('独立导出', '导出的文件是可自行移动的副本。设置也只另存到指定的新位置。'),
        ];
    }

    function paint() {
        Object.assign(w, {
            dialog_title: form.title, dialog_accept: form.accept, dialog_cancel: form.cancel,
            dialog_warning: form.warning, form_rows: form.rows, form_shortcuts: Object.keys(form.links),
            form_searchable: false, form_query: '', dialog: 'form',
        });
    }
    function open(title, rows, accept, submit, links = {}, cancel = '取消', onCancel = close) {
        form = { title, rows, accept, submit, links, cancel, onCancel, warning: '' };
        paint();
    }
    function close() { form = null; w.dialog = ''; }
    function receipt(title, text) { open(title, [note(text)], '返回', close, {}, ''); }
    function warn(text) { form.warning = text; w.dialog_warning = text; }
    function value(key) {
        const row = form.rows.find(item => item.key === key);
        return row.kind === 'choice' || row.kind === 'toggle' ? row.index : row.kind === 'check' ? row.checked : row.text.trim();
    }
    function change(key, text) {
        const row = form.rows.find(item => item.key === key);
        if (!row?.editable) return;
        if (row.kind === 'choice' || row.kind === 'toggle') row.index = Number(text);
        else if (row.kind === 'check') row.checked = text === '1';
        else row.text = text;
        if (row.kind !== 'text') w.form_rows = form.rows;
        if (form.warning) warn('');
    }
    function finish(accepted) {
        if (accepted) form.submit();
        else form.onCancel();
    }
    function shortcut(index) { Object.values(form.links)[index]?.(); }
    function resetView() {
        clearTimeout(timer);
        close();
        w.query = ''; w.filter = 0; w.show_details = false;
        state.selectedLoader = '';
        if (state.loaderTeam) {
            state.profile = state.loaderTeam.previousProfile;
            state.selected = state.loaderTeam.previousSelected;
            state.loaderTeam = null;
        }
        state.empty = false;
        state.problem = null;
        requiresLoader = false;
        state.settingsPending = false;
        if (target === 'pending') target = 'bound';
        w.ready = true; w.loading = false; w.drop_hover = false;
        w.issue = false; w.deployment_progress = ''; w.deployment_count = '';
        libraryView(w); go('library');
    }
    function showLibrary(showDetails = false) {
        state.selectedLoader = '';
        if (state.loaderTeam) {
            close();
            w.query = ''; w.filter = 0;
            libraryView(w); go('library');
        } else {
            resetView();
        }
        w.show_details = showDetails;
    }
    function gallery(group = 0) {
        const groups = {
            '模组与预设': [
                ['模组库', resetView], ['首次选择资料库', () => action('setup')], ['空资料库', () => action('empty')],
                ['拖入压缩包', () => action('drop')], ['导入 MOD', () => action('packages')],
                ['管理预设', () => { resetView(); w.dialog = 'profiles'; }], ['管理版本', () => action('versions')],
                ['主加载器', () => action('loader')], ['自动保存失败', () => action('unsaved')],
                ['主加载器 · 未导入', () => selectLoader('missing', defaultLoaderOptions)],
                ['主加载器 · 已导入未启用', () => showLoaderExample('disabled', defaultLoaderOptions)],
                ['主加载器 · 已启用', () => showLoaderExample('enabled', allLoaderOptions)],
            ],
            '工具与迁移': [
                ['MOD 设置', () => go('settings')], ['兼容性检查', () => go('check')], ['兼容性阻断', () => { action('blocked'); go('check'); }],
                ['迁移预设', () => go('migration')], ['重叠的来源目录', () => action('mapping')],
                ['迁入结果', () => action('migration-result')], ['接续 Arsenal 部署', () => action('adopt-arsenal')],
                ['资料库', () => go('storage')], ['核对上次部署', () => action('recover-deploy')],
                ['还原并交还', () => action('restore-arsenal')],
            ],
            '部署与恢复': [
                ['部署差异', () => action('deployment-changes')], ['部署预览', () => action('deploy')],
                ['部署进度', () => action('progress')], ['清除部署', () => action('clear-deploy')],
                ['独立导出', () => action('export')], ['选择游戏目录', () => action('game-target')],
                ['部署中断', () => { action('pending'); go('storage'); }], ['操作未完成', () => action('error')],
            ],
            '首页状态': [
                ['处理上次操作', () => action('pending')], ['查看兼容性问题', () => action('blocked')],
                ['核对迁入差异', () => action('migrationReview')], ['更新部署记录', () => action('recordOnly')],
                ['核对 MOD 设置', () => { state.settingsPending = true; libraryView(w); }],
            ],
        };
        const options = Object.values(groups)[group];
        const links = Object.fromEntries(Object.keys(groups).map((label, i) => [label, () => gallery(i)]));
        open('界面示例', [pick('scene', Object.keys(groups)[group], options.map(([label]) => label)),
            note('这些界面使用示例数据。切换场景不会读取游戏文件或运行 Steam。')], '打开示例', () => {
            const run = options[value('scene')][1];
            resetView();
            run();
        }, links, '返回');
    }

    function openLoaderTeam() {
        if (state.loaderTeam) return;
        resetView();
        const mods = listMods().map(mod => mod.id === 'audio'
            ? { ...mod, name: '补给计时器', description: '协作示例中仅匹配 Chef，用于显示补给冷却计时。' }
            : { ...mod });
        state.loaderTeam = {
            primary: 'Boot', previousProfile: state.profile, previousSelected: state.selected, mods,
            presets: [
                { id: 'daily', name: '日常作战', order: ['hud', 'radio', 'audio'], paused: new Set() },
                { id: 'night', name: '夜间任务', order: ['hud', 'night'], paused: new Set() },
                { id: 'photo', name: '探索与截图', order: ['light'], paused: new Set() },
            ],
        };
        state.profile = 'daily';
        state.selected = 'audio';
        refresh();
    }

    function teamAssignment(id) {
        const primary = state.loaderTeam.primary;
        const support = teamSupport[id];
        if (!support) return { label: '独立', group: null };
        if (support.includes(primary)) return { label: primary, group: 'main' };
        if (primary === 'Boot' && support.includes('Chef')) return { label: 'Chef 协助', group: 'assist' };
        return { label: primary === '停用' ? '已停用' : '未匹配', group: 'unmatched' };
    }

    function teamRoles() {
        const result = { main: [], assist: [], unmatched: [] };
        for (const id of enabled()) {
            const { group } = teamAssignment(id);
            if (group) result[group].push(name(id));
        }
        return result;
    }

    function loaderPanel() {
        if (!state.loaderTeam) return {
            loader_tabs: [], loader_index: 0, loader_primary: '', loader_primary_note: '',
            loader_assist: '', loader_assist_note: '',
        };
        const { primary } = state.loaderTeam;
        const { main, assist, unmatched } = teamRoles();
        return {
            loader_tabs: teamLoaders, loader_index: teamLoaders.indexOf(primary),
            loader_primary: primary === '停用' ? '已停用' : primary + ' 主用',
            loader_primary_note: unmatched.length ? unmatched.length + ' 项未匹配' : main.length + ' 个 MOD',
            loader_assist: assist.length ? 'Chef 协助' : '',
            loader_assist_note: assist.length ? assist.length + ' 个 MOD' : '未触发',
        };
    }

    function selectTeamLoader(label) {
        if (!teamLoaders.includes(label)) return;
        state.loaderTeam.primary = label;
        close();
        refresh();
    }

    function loaderInfo(role) {
        if (!state.loaderTeam || !['main', 'assist'].includes(role)) return;
        if (role === 'assist' && !teamRoles().assist.length) return;
        if (role === 'main' && state.loaderTeam.primary === '停用') return;
        pickLoader('loader:' + (role === 'assist' ? 'Chef' : state.loaderTeam.primary));
    }

    function loaderDetail(id) {
        if (!id) return null;
        if (state.loaderTeam) {
            const tab = id.startsWith('loader:') ? id.slice(7) : '';
            if (!teamLoaders.slice(0, 3).includes(tab)) return null;
            const active = state.loaderTeam.primary === tab;
            const { main, assist, unmatched } = teamRoles();
            const assisting = !active && tab === 'Chef' && assist.length > 0;
            const handled = active ? main : assisting ? assist : [];
            const lines = [
                teamNotice,
                active ? tab + ' 主用' : assisting ? 'Chef 协助' : '未参与当前预设的分工',
                ...(handled.length ? [handled.join('、')] : []),
                ...(active && unmatched.length ? ['未匹配 · ' + unmatched.join('、')] : []),
            ];
            return { tab, active, name: tab, description: lines.join('\n'), stats: handled.length + ' 个 MOD', build: '', options: [] };
        }
        const entry = loader();
        if (id !== loaderId || entry.status === 'missing') return null;
        const active = entry.status === 'enabled';
        return {
            tab: 'MDL3', active, name: entry.name,
            description: 'MDL3 主加载器示例，由所有预设共用。当前预设启用普通 MOD 时，主加载器才会加入部署或导出。',
            stats: '已选 ' + loaderFileCount(entry.options) + ' / 5 个文件',
            build: loaderName + ' · 1 个版本',
            options: loaderParts.map((part, index) => ({
                name: part.name,
                note: active && part.key === 'main' ? part.note + ' 主用时必须保留此项。' : part.note,
                index, on: entry.options[part.key], conflict_mark: false, conflict_jump: false, variants: [], variant: -1,
            })),
        };
    }

    function pickLoader(id) {
        if (!loaderDetail(id)) return false;
        state.selectedLoader = id;
        close();
        w.show_details = true;
        libraryView(w);
        go('library');
        return true;
    }

    function toggleLoaderOption(id, index) {
        if (id !== loaderId || !loaderDetail(id) || !loaderParts[index]) return;
        const entry = loader();
        const key = loaderParts[index].key;
        if (entry.status === 'enabled' && key === 'main') return;
        entry.options = { ...entry.options, [key]: !entry.options[key] };
        refresh();
    }

    function showLoaderExample(status, options) {
        selectLoader(status, options);
        pickLoader(loaderId);
    }

    function selectLoader(status, options = loader().options) {
        Object.assign(loader(), { status, options });
        if (status === 'missing') loader().name = loaderName;
        if (requiresLoader && !state.empty && (state.problem === 'blocked' || state.problem === null)) {
            state.problem = status === 'enabled' ? null : 'blocked';
        }
        close();
        refresh();
    }

    function inspectLoader(options = defaultLoaderOptions) {
        open('检查导入内容', [
            heading(loaderName), note('示例压缩包 · mdl3.6.zip · 共 5 个文件'),
            note('已识别主加载器。收藏后，在左栏单独管理。所有预设共用。'),
            heading('可选内容 · 所有预设共用'), ...loaderFields(options),
        ], '检查选中的文件', () => {
            const selected = chosenLoaderOptions();
            open('确认入库', [
                note(loaderName + ' · ' + loaderFileCount(selected) + ' 个文件' +
                    '\n确认后收藏这个版本。没有选择的内容也会留在版本记录中。'),
            ], '确认入库', () => {
                selectLoader('disabled', selected);
                signal('已导入主加载器 · 尚未启用');
            }, {}, '返回选项', () => inspectLoader(selected));
        });
    }

    function manageLoader() {
        if (state.loaderTeam) {
            return open('管理主加载器 · 协作演示', [
                note(teamNotice),
                { ...pick('team-loader', '主用加载器', teamLoaders), index: teamLoaders.indexOf(state.loaderTeam.primary) },
            ], '切换主用', () => selectTeamLoader(teamLoaders[value('team-loader')]));
        }
        const { status, options } = loader();
        if (status === 'missing') {
            return open('导入主加载器', [
                note('只有已核实的主加载器会进入这里。也可以拖入解压后的文件夹。'),
            ], '选择压缩包', () => inspectLoader());
        }
        return open('管理主加载器', [
            note('所有预设共用这一项。启用 MOD 时才会把对应的加载器文件加入导出。'),
            { ...pick('loader', '共享主加载器', ['不使用主加载器', loader().name]), index: status === 'enabled' ? 1 : 0 },
        ], '核对选择', () => {
            if (value('loader') === 0) return disableLoader();
            if (value('loader') !== 1) return warn('请选择一个加载器或停用。');
            return confirmLoader(options);
        });
    }

    function disableLoader() {
        return open('停用主加载器？', [note('各预设将共用停用状态。')], '停用', () => {
            selectLoader('disabled');
            signal('已关闭主加载器');
        });
    }

    function confirmLoader(options) {
        return open('核对主加载器', [
            note('选定后由所有预设共用。请保持主项开启。'),
            note('运行组件 3.6 已匹配。实际效果仍需在游戏中核对。'),
            ...loaderFields(options),
        ], '应用到所有预设', () => {
            const selected = chosenLoaderOptions();
            if (!selected.main && !selected.addon) return warn('请先选内容，或只收藏这个包');
            if (!selected.main) return warn('请开启主加载器的主项');
            selectLoader('enabled', selected);
            signal('主加载器已更新，由所有预设共用');
        });
    }

    function selectLoaderTab(label) {
        if (state.loaderTeam) return selectTeamLoader(label);
        const { status, options } = loader();
        if (label === '停用' && status === 'enabled') {
            selectLoader('disabled');
            signal('已关闭主加载器');
        } else if (label === 'MDL3' && status === 'disabled') {
            selectLoader('enabled', { ...options, main: true });
            signal('主加载器已更新，由所有预设共用');
        }
    }

    function progress(title, extraFiles = 0) {
        if (state.loaderTeam) return receipt('加载器协作演示', teamNotice);
        close();
        w.loading = true;
        const stages = ['正在核对目标文件', '正在准备部署文件', '正在写入游戏目录', '正在核对部署结果'];
        let step = 0;
        const next = () => {
            if (step === stages.length) {
                w.loading = false; w.deployment_progress = ''; w.deployment_count = '';
                receipt(title, '示例流程已完成。没有写入游戏目录，也没有启动游戏。');
                return;
            }
            w.deployment_progress = stages[step];
            const total = 12 + extraFiles;
            w.deployment_count = [3, 7, 10, total][step++] + ' / ' + total + ' 个文件';
            timer = setTimeout(() => {
                next();
                publish();
            }, 800);
        };
        next();
    }

    function editName(cmd) {
        const loaderTab = loaderDetail(state.selectedLoader)?.tab;
        if (cmd === 'rename-mod' && loaderTab && loaderTab !== 'MDL3') {
            return receipt('加载器协作演示', '协作分工中的加载器名称仅供预览。');
        }
        const mod = loaderTab === 'MDL3' ? loader() : selected();
        if (cmd === 'rename-mod' && !mod) return;
        const [title, initial, accept] = {
            'new-profile': ['新建预设', '', '创建并切换'],
            'copy-profile': ['复制当前预设', profile().name + ' 副本', '创建并切换'],
            'rename-profile': ['重命名当前预设', profile().name, '保存名称'],
            'rename-mod': ['修改显示名', mod?.name, '保存'],
        }[cmd];
        open(title, [note(cmd === 'copy-profile' ? '复制启用名单和加载顺序。版本和可选内容仍由所有预设共用。' : '更改只保留在此次预览中。'),
            input('name', cmd === 'rename-mod' ? '显示名称' : '预设名称', initial)], accept, () => {
            const label = value('name');
            if (!label) return warn('名称不能为空。');
            if (cmd === 'rename-mod') mod.name = label;
            else if (cmd === 'rename-profile') profile().name = label;
            else {
                const copy = cmd === 'copy-profile';
                const id = 'example-' + nextId++;
                listPresets().push({ id, name: label, order: copy ? [...profile().order] : [], paused: new Set(copy ? profile().paused : []) });
                state.profile = id;
            }
            close(); refresh(); signal('已保存示例名称');
        });
    }

    function deploy(cmd) {
        if (state.loaderTeam) return receipt('加载器协作演示', teamNotice);
        if (state.problem === 'recordOnly' && cmd === 'deploy') {
            return open('更新部署记录', [heading(profile().name), note('游戏文件与本次预设一致，只更新资料库中的部署记录。')],
                '确认更新记录', () => { resetView(); signal('示例部署记录已更新'); });
        }
        const [title, button, result] = {
            'deploy': ['部署到游戏预览', '确认部署', '部署完成'],
            'deploy-launch': ['部署并启动', '确认并启动', '部署与启动预览完成'],
            'clear-deploy': ['清除部署预览', '确认清除', '已清除示例部署'],
            'restore-arsenal': ['还原接手前的文件', '确认还原', '已还原示例文件'],
        }[cmd];
        const clearing = cmd === 'clear-deploy';
        const loaderFiles = clearing || cmd === 'restore-arsenal' ? 0 : loaderFilesInPlan();
        const loaderDetails = loaderFiles ? [
            heading(loader().name),
            note('MDL3 · 2 个文件' + (loader().options.addon ? '\nAddon · Data Hub 0.7.5 · 3 个文件' : '')),
        ] : [];
        open(title, [heading(profile().name), note(game),
            note(clearing ? '文件：移除 12 · 保留资料库内的 MOD 和预设' : `文件：新增 ${3 + loaderFiles} · 替换 2 · 移除 1\n硬链接涉及 18.4 MB · 将复制 6.8 MB`),
            heading('内容变化'), ...enabled().map(id => note(name(id) + (clearing ? ' · 移除游戏端文件' : ' · ' + listMods().find(m => m.id === id).files + ' 个文件'))),
            ...(loaderFiles ? [loaderPlanNote(loaderFiles)] : []),
            note('操作仅在示例中演示。')], button, () => {
            if (cmd === 'restore-arsenal') target = 'restored';
            else target = clearing ? 'cleared' : 'bound';
            refresh(); progress(result, loaderFiles);
        }, { 文件明细: () => open('变动文件明细', [
            heading('data'), note('1a2bc340.patch_0\n1a2bc340.patch_0.stream\n1a2bc340.patch_0.gpu_resources'), ...loaderDetails,
        ],
            '返回部署预览', () => deploy(cmd), {}, '') });
    }

    function action(cmd, argument = '') {
        if (state.loaderTeam && (cmd === 'launch' || cmd === 'export')) {
            return receipt('加载器协作演示', teamNotice);
        }
        switch (cmd) {
            case 'examples': return gallery();
            case 'loader-team': return openLoaderTeam();
            case 'loader-detail':
                resetView(); return showLoaderExample('enabled', { main: true, addon: false });
            case 'loader-select': return selectLoaderTab(argument);
            case 'loader-info': return loaderInfo(argument);
            case 'setup': resetView(); w.ready = false; w.can_default = true; w.setup_hint = '请选择保存 MOD 和预设的位置。'; return;
            case 'empty':
                resetView(); state.empty = true; return selectLoader('missing', defaultLoaderOptions);
            case 'drop':
                resetView();
                w.drop_hover = true;
                timer = setTimeout(() => {
                    w.drop_hover = false;
                    publish();
                }, 2400);
                return;
            case 'open': case 'create': case 'default': case 'change-library':
                return open(cmd === 'create' ? '新建资料库' : '打开资料库', [directory(folder), note('选择示例目录后返回模组库。')], '继续', resetView);
            case 'unsaved': return open('自动保存未完成', [note('示例资料库暂时无法写入。请检查剩余空间后重试。')], '重试保存', close);
            case 'error': return receipt('操作未完成', '文件正在被其他程序使用。请关闭游戏并稍后重试。');
            case 'new-profile': case 'copy-profile': case 'rename-profile': case 'rename-mod': return editName(cmd);
            case 'delete-profile': {
                const presets = listPresets();
                const other = presets.filter(p => p !== profile());
                return open('删除其他预设', [pick('profile', '选择预设', other.map(p => p.name))], '继续', () => {
                    const p = other[value('profile')];
                    open('删除预设？', [note(p.name + ' · 删除预设不会移除已入库的 MOD。')], '删除', () => {
                        presets.splice(presets.indexOf(p), 1); close(); refresh();
                    });
                });
            }
            case 'remove-member': return open('从本预设移出？', [note(name(argument) + ' 仍会保留在资料库和其他预设中。')], '移出', () => {
                profile().order = profile().order.filter(id => id !== argument); profile().paused.delete(argument); close(); refresh();
            });
            case 'packages': case 'package-folder':
                return open('选择要检查的包', [note('Frontier HUD.zip · 2 份内容'), pick('package', 'MOD 包', ['边境战术标记', '边境战术标记 · 精简版'])],
                    '查看内容', () => action('inspect-package', value('package') ? '边境战术标记 · 精简版' : '边境战术标记'));
            case 'inspect-package': return open('检查导入内容', [heading(argument), note('v1.4 · 8 个文件 · 14.6 MB'),
                check('main', '任务目标和队友标记'), check('fx', '光晕特效', false), pick('color', '指示色', ['琥珀黄', '冰蓝', '原版配色'])],
                '检查选中的文件', () => {
                    if (!value('main') && !value('fx')) return warn('请至少选择一项内容。');
                    const count = (value('main') ? 6 : 0) + (value('fx') ? 2 : 0);
                    open('确认入库', [note(argument + ' · ' + count + ' 个文件'), check('enable', '在当前预设中启用')], '确认入库', () => {
                        const id = 'import-' + nextId++;
                        listMods().push({ id, name: argument, files: count, version: '1.4', size: '14.6 MB', description: '标记队友和任务目标。' });
                        if (value('enable')) profile().order.push(id);
                        state.selected = id; showLibrary(); signal('已添加示例 MOD');
                    });
                });
            case 'versions': {
                const detail = loaderDetail(state.selectedLoader);
                if (detail) {
                    if (detail.tab !== 'MDL3') return receipt('管理版本', '协作演示项没有已入库的加载器版本。');
                    return open('管理版本', [heading(detail.name), pick('version', '已入库的版本', ['3.6 · 当前']),
                        note('当前示例仅有这一份已入库版本。')], '返回', close, {}, '');
                }
                if (!selected()) return;
                return open('管理版本', [heading(selected().name), pick('version', '已入库的版本', [selected().version + ' · 当前', '1.0.0 · 旧版']),
                note('所有预设共用版本与可选内容。')], '继续', () => {
                    const version = value('version') ? '1.0.0' : selected().version;
                    open('核对新版本', [note(selected().name + ' · v' + version), check('retain', '沿用已选择的内容')], '查看受影响的预设', () =>
                        open('切换共用版本？', listPresets().filter(p => p.order.includes(state.selected)).map(p => note(p.name)), '确认切换', () => {
                            selected().version = version; close(); refresh();
                        }));
                }, { 导入新版本: () => action('packages') });
            }
            case 'mod-updates': {
                const item = loaderDetail(state.selectedLoader);
                const mdl = item?.tab === 'MDL3';
                const mod = listMods().find(entry => entry.id === argument) ?? selected();
                if (!mdl && !mod) return;
                const id = mdl ? loaderId : mod.id;
                const build = mdl ? '3.6.0-dev.1' : mod.version;
                const title = mdl ? loaderName : mod.name;
                const saved = updateSources.get(id);
                const sources = saved ?? { github: mdl ? 'Zer0TheObserver/MDL3-preview' : '', nexus: mdl ? '' : '20017' };
                const fields = [
                    heading(title),
                    input('github', 'GitHub 仓库', sources.github),
                    input('nexus', 'Nexus 作品地址或编号', sources.nexus),
                    input('version', '当前构建的版本号', saved?.versions.get(build) ?? build),
                    note('离线示例 · 所填来源保留在本次预览'),
                ];
                return open('检查 MOD 更新', fields, '检查更新', () => {
                    const local = value('version');
                    const providers = [['github', 'GitHub'], ['nexus', 'Nexus']].filter(([key]) => value(key));
                    if (!providers.length) return warn('请先填写至少一个更新来源');
                    const results = providers.flatMap(([key, label]) => {
                        const remote = demoReleaseVersion[id]?.[key] ?? build;
                        return [heading(label), note(demoComparison(local, remote) + ' · ' + remote)];
                    });
                    open('更新结果', [heading(title), note('当前版本 · ' + (local || '未填写')),
                        note('离线示例'), ...results], '返回', close, {}, '');
                }, { 保存来源: () => {
                    const versions = saved?.versions ?? new Map();
                    versions.set(build, value('version'));
                    updateSources.set(id, { github: value('github'), nexus: value('nexus'), versions });
                    close(); signal('示例更新来源已保存');
                } });
            }
            case 'app-settings': return open('管理器设置', [
                toggle('check-on-startup', '启动后检查管理器更新', checkStartup),
                toggle('auto-download', '后台下载新版正式包，重启安装前询问', autoDownload),
                toggle('check-prerelease', '检查更新时包含测试版', checkPrerelease,
                    '测试版只显示发布信息，不自动安装。'),
            ], '保存设置', () => {
                const next = value('check-prerelease') === 0;
                const startup = value('check-on-startup') === 0;
                const download = value('auto-download') === 0;
                close();
                if (next !== checkPrerelease || startup !== checkStartup || download !== autoDownload) {
                    checkStartup = startup;
                    autoDownload = download;
                    checkPrerelease = next;
                    signal('管理器设置已保存');
                }
            });
            case 'app-updates': return open('更新结果', [
                heading('DiveCrate'),
                note('当前版本 · 0.4.0'),
                heading('正式版'),
                note('公开版本与当前版本相同 · v0.4.0 · 示例'),
                ...(checkPrerelease ? [heading('测试版'), note('发现更新 · v0.5.0-beta.1 · 示例')] : []),
            ], '返回', close, { '打开 GitHub': () => { close(); signal('示例中已选择 GitHub 发布页'); } }, '');
            case 'loader': return manageLoader();
            case 'analyze': case 'show-conflicts': return go('check');
            case 'pending': case 'blocked': case 'migrationReview': case 'recordOnly':
                state.problem = cmd;
                if (cmd === 'blocked') {
                    requiresLoader = true;
                    Object.assign(loader(), { status: 'missing', options: defaultLoaderOptions, name: loaderName });
                }
                if (cmd === 'pending') target = 'pending';
                libraryView(w); return;
            case 'review-conflict': {
                const [a, b] = overlap();
                const locate = id => { state.selected = id; showLibrary(true); };
                return open(name(a) + ' 与 ' + name(b), [note('两边都修改了 2 处资源，当前 ' + name(b) + ' 优先。'), heading('涉及的可选内容'), note('任务标记、补给箱发光')],
                    '返回', close, { ['定位 ' + name(a)]: () => locate(a), ['定位 ' + name(b)]: () => locate(b) }, '');
            }
            case 'prefer-conflict': {
                const [a, b] = overlap();
                return open('调整重叠项的优先级', [note('将 ' + name(a) + ' 放在 ' + name(b) + ' 之后。')], '确认并自动保存', () => {
                    const order = profile().order; order.splice(order.indexOf(a), 1); order.splice(order.indexOf(b) + 1, 0, a); close(); refresh();
                });
            }
            case 'arsenal-manual': return open('核对 Arsenal 来源', [directory('E:\\Arsenal'), note(source)], '继续核对', () => action('arsenal-auto'));
            case 'arsenal-last': case 'arsenal-auto': return open('选择要迁入的预设', [note(source), check('daily', '边境巡逻 · 上次部署'), check('photo', '自由摄影 · 当前选中', false), directory('E:\\Arsenal\\Mods')],
                '确认并检查文件', () => value('daily') || value('photo') ? action('map-order') : warn('请至少选择一套预设。'),
                { 全选: () => { change('daily', '1'); change('photo', '1'); }, 取消全选: () => { change('daily', '0'); change('photo', '0'); } });
            case 'mapping': return open('核对来源目录', [note('两份 MOD 目录都包含同名压缩包，请指定原始来源。'), directory('E:\\Arsenal\\Mods')], '确认并检查', () => action('map-order'));
            case 'map-order': return open('原管理器如何排序？', [pick('order', '加载顺序', ['越靠下优先级越高', '越靠上优先级越高'])], '继续', () => action('review-import'));
            case 'review-import': return open('核对迁移内容', [heading('边境巡逻'), note('2 个可复制 · 1 个缺失'), pick('shared', '共用配色', ['保留原有配色', '使用迁入配色']), check('skip', '跳过缺失的文件并保留记录', false)],
                '确认复制', () => value('skip') ? action('migration-result') : warn('请确认如何处理缺失文件。'));
            case 'migration-result': return open('迁入结果', [heading('边境巡逻'), note('已复制 2 个 MOD，保留 1 条缺失记录。')], '使用迁入预设', () => action('use-migrated-profile'), { 设为共用主加载器: () => action('loader') });
            case 'use-migrated-profile':
                if (!listPresets().some(p => p.id === 'migrated')) listPresets().push({ id: 'migrated', name: '边境巡逻', order: ['hud', 'night', 'radio'], paused: new Set(['radio']) });
                state.profile = 'migrated'; return showLibrary();
            case 'review-migration': return open('核对迁入后的变化', [heading('边境巡逻'), note('全息作战界面 · 任务标记\n来源：琥珀黄　当前：冷白'), note('撤离广播 · 缺少来源文件')], '接受并继续预览', () => deploy('deploy'));
            case 'adopt-arsenal': return open('发现已有游戏补丁', [note(game), note(source)], '核对 Arsenal 部署', () =>
                open('核对上次部署的预设', [pick('profile', '上次部署', ['边境巡逻', '自由摄影'])], '检查已安装文件', () =>
                    open('继续管理 Arsenal 部署', [note('12 个文件均已核对。接续后请只使用 DiveCrate 管理这些文件。')], '确认接续管理', () => {
                        target = 'adopted'; close(); go('storage');
                    })), { 改选数据文件: () => action('arsenal-manual') });
            case 'deployment-changes': return open('查看部署差异', [heading('日常作战 → ' + profile().name),
                ...listMods().filter(m => (!argument || m.id === argument) && (enabled().includes(m.id) !== ['hud', 'radio', 'map', 'audio'].includes(m.id) || (m.id === 'hud' && state.hudChanged)))
                    .map(m => note(m.name + (enabled().includes(m.id) ? ' · 启用或更新' : ' · 停用'))),
                ...(!argument && loaderFilesInPlan() ? [loaderPlanNote(loaderFilesInPlan())] : []),
            ], '关闭', close, {}, '');
            case 'deploy': case 'deploy-launch': case 'clear-deploy': case 'restore-arsenal': return deploy(cmd);
            case 'launch': return open('启动游戏', [note('已与上次部署记录一致。预览不会打开 Steam。')], '确认启动', () => receipt('启动预览完成', game));
            case 'progress': return progress('部署完成');
            case 'export': return open('导出到新的文件夹', [directory('E:\\导出'), input('name', '文件夹名称', profile().name)], '查看操作清单', () => {
                const path = value('path') + '\\' + value('name');
                const loaderFiles = loaderFilesInPlan();
                open('核对导出清单', [note(path), heading('将导出'), ...enabled().map(id => note(name(id))),
                    ...(loaderFiles ? [loaderPlanNote(loaderFiles)] : []),
                ], '确认独立导出', () => receipt('独立导出完成', path));
            });
            case 'game-target': return open('确认 Steam 游戏目录', [note(game)], '记住并继续', () => { target = 'bound'; close(); refresh(); },
                { 改选目录: () => open('选择游戏目录', [directory(game)], '记住并继续', () => { target = 'bound'; close(); refresh(); }) });
            case 'release-game-target': case 'handoff-arsenal': return open(cmd === 'handoff-arsenal' ? '交还管理' : '解除关联', [note(game), note('资料库内的 MOD 和预设会保留。')], '确认', () => {
                target = 'unbound'; close(); go('storage');
            });
            case 'recover-deploy': return open('核对上次部署', [note(game), note('上次部署在写入期间中断。请关闭游戏后继续。')], '核对并恢复', () => {
                target = 'bound'; state.problem = null; refresh(); receipt('核对完成', '已恢复示例中的上次部署。');
            });
            case 'verify-output': case 'dismiss-output': return open(cmd === 'verify-output' ? '核对原位置' : '停止核对？',
                cmd === 'verify-output' ? [note(argument), directory('E:\\导出')] : [note(argument), note('停止核对会移除这条待办记录。')], '确认', () => {
                    const i = outputs.indexOf(argument);
                    if (i >= 0) outputs.splice(i, 1);
                    close(); refresh();
                });
            case 'verify-library': return receipt('检查文件完整性', state.empty ? '资料库还没有 MOD。' : '已核对 7 个版本，未发现缺失或损坏的文件。');
            case 'refresh-volume': return signal('已刷新示例磁盘用量');
            default: throw new Error('未配置的预览命令 ' + cmd);
        }
    }

    return {
        mount(window) { w = window; },
        get active() { return !!form; },
        get pending() { return outputs.length; },
        get loaderId() { return !state.loaderTeam && loader().status !== 'missing' ? loaderId : ''; },
        get loaderName() { return state.loaderTeam ? '加载器协作演示' : loader().status === 'missing' ? '' : loader().name; },
        get loaderEnabled() { return state.loaderTeam ? state.loaderTeam.primary !== '停用' : loader().status === 'enabled'; },
        get loaderFilesInPlan() { return loaderFilesInPlan(); },
        get conflict() { return overlap().length === 2 && !state.empty; },
        cards, action, change, finish, shortcut, restore: paint, loaderPanel, loaderDetail, pickLoader, toggleLoaderOption,
        loaderMeta(id, enabled) {
            return state.loaderTeam ? (enabled ? teamAssignment(id).label : '已停用') : null;
        },
        folder(key) { change(key, 'E:\\示例目录'); },
        dispose() { clearTimeout(timer); },
    };
}
