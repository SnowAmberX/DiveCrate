import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createInterface } from 'node:readline';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { createScenes } from './scenes.mjs';
import { createSettingsPreview } from './settings.mjs';

const { values } = parseArgs({
    options: {
        compact: { type: 'boolean' }, check: { type: 'boolean' }, host: { type: 'boolean' },
        'loader-team': { type: 'boolean' }, 'loader-detail': { type: 'boolean' },
        watch: { type: 'boolean' }, screenshot: { type: 'string' },
    },
});
const sceneFlags = ['loader-team', 'loader-detail'].filter(flag => values[flag]);
if (sceneFlags.length > 1) throw new Error('请选择一个加载器演示场景。');
const modes = ['host', 'check', 'watch', 'screenshot'].filter(mode => values[mode] !== undefined);
if (modes.length > 1) {
    throw new Error('--host、--check、--watch 和 --screenshot 只能选择一项。');
}

const startScene = sceneFlags[0] ?? (values.host ? process.env.DIVECRATE_PREVIEW_SCENE : undefined);

if (!values.host && !values.check) {
    const repo = fileURLToPath(new URL('../../', import.meta.url));
    const project = fileURLToPath(new URL('../../desktop-wpf/DiveCrate.csproj', import.meta.url));
    const previewArgs = ['--preview', fileURLToPath(import.meta.url)];
    if (values.compact) previewArgs.push('--compact');
    if (values.screenshot) previewArgs.push('--screenshot', resolve(repo, values.screenshot));
    const dotnetArgs = values.watch
        ? ['watch', '--project', project, 'run']
        : ['run', '--project', project];
    const child = spawnSync('dotnet', [...dotnetArgs, '--', ...previewArgs], {
        cwd: repo,
        env: {
            ...process.env,
            DIVECRATE_PREVIEW_NODE: process.execPath,
            DIVECRATE_PREVIEW_SCENE: startScene ?? '',
        },
        stdio: 'inherit',
    });
    if (child.error) throw child.error;
    process.exit(child.status ?? 1);
}

const size = values.compact ? [760, 500] : [1152, 688];
const previewStatus = '实时预览 · 示例数据';
const mods = [
    { id: 'hud', name: '全息作战界面', files: 7, size: '18.4 MB', version: '1.2.1', description: '调整任务标记、队友状态与交互提示。可逐项启用需要的界面内容。' },
    { id: 'night', name: '夜间能见度', files: 3, size: '6.8 MB', version: '0.9.4', description: '提高夜间地图中部分场景和物品的可见度。' },
    { id: 'radio', name: '撤离广播 · 简体中文', files: 2, size: '24.6 MB', version: '2.1.0', description: '替换撤离倒计时与穿梭机抵达时的广播提示。' },
    { id: 'map', name: '小地图高对比度', files: 4, size: '2.3 MB', version: '1.0.3', description: '用更清晰的轮廓区分地图图标。' },
    { id: 'light', name: '柔和探照灯 / Soft Floodlight', files: 2, size: '9.2 MB', version: '1.1.0', description: '调整照明范围和反射效果。' },
    { id: 'audio', name: '命中音效', files: 5, size: '12.0 MB', version: '0.8.2', description: '为近距离战斗添加一组更短的命中提示。' },
];
const presets = [
    { id: 'daily', name: '日常作战', order: ['hud', 'radio', 'map', 'audio'], paused: new Set() },
    { id: 'night', name: '夜间任务', order: ['hud', 'night', 'radio'], paused: new Set(['radio']) },
    { id: 'photo', name: '探索与截图', order: ['light'], paused: new Set() },
];
const deployed = [...presets[0].order];
const hudOptions = [
    { name: '任务标记', note: '为任务目标加上容易识别的轮廓。', on: true, variants: [], variant: -1 },
    { name: '补给箱发光', note: '为地图中的补给箱加上柔和高亮。', on: true, variants: [], variant: -1 },
    { name: '推进器冷却提醒', note: '冷却完成后显示短提示。', on: false, variants: [], variant: -1 },
    { name: '界面配色', note: '调整高亮提示的颜色。', on: true, variants: ['琥珀黄', '冷白'], variant: 0 },
].map((option, index) => ({ ...option, index, conflict_mark: false, conflict_jump: false }));

const state = { profile: 'night', selected: 'hud', selectedLoader: '', alphabetical: false, page: 'library', hudChanged: false };
const listMods = () => state.loaderTeam?.mods ?? mods;
const listPresets = () => state.loaderTeam?.presets ?? presets;
const profile = () => listPresets().find(item => item.id === state.profile);
const settings = createSettingsPreview(id => state.empty ? null : profile().order.includes(id) && !profile().paused.has(id));
let publishAsync = () => {};
const scenes = createScenes({
    state, listMods, listPresets, profile, libraryView, setPage,
    publish: () => publishAsync(),
});
const originalOptions = hudOptions.map(({ on, variant }) => ({ on, variant }));
const optionsChanged = () => {
    state.hudChanged = hudOptions.some(({ on, variant }, index) =>
        on !== originalOptions[index].on || variant !== originalOptions[index].variant);
};

function libraryView(window) {
    const mods = listMods();
    const presets = listPresets();
    const active = profile();
    const { order, paused } = active;
    const enabled = order.filter(id => !paused.has(id));
    const query = window.query.trim().toLowerCase();
    const visible = [...order.map(id => mods.find(mod => mod.id === id)), ...mods.filter(mod => !order.includes(mod.id))]
        .filter(mod => !state.empty && mod.name.toLowerCase().includes(query)
            && (window.filter === 0 || enabled.includes(mod.id) === (window.filter === 1)));
    if (state.alphabetical) visible.sort((a, b) => Buffer.compare(Buffer.from(a.name.toLowerCase()), Buffer.from(b.name.toLowerCase())));
    const sortable = !state.alphabetical && !query && window.filter === 0;
    const selected = visible.find(mod => mod.id === state.selected) ?? visible[0];
    state.selected = selected?.id ?? '';
    const loaderDetail = scenes.loaderDetail(state.selectedLoader);
    if (!loaderDetail) state.selectedLoader = '';
    const changed = mods.filter(mod =>
        enabled.includes(mod.id) !== deployed.includes(mod.id) || (mod.id === 'hud' && enabled.includes(mod.id) && state.hudChanged));
    const changedOrder = changed.length === 0 && enabled.some((id, index) => id !== deployed[index]);
    const changedCount = changed.length + Number(scenes.loaderFilesInPlan > 0);
    const pending = changedCount > 0 || changedOrder;
    const deploymentState = state.problem ?? (enabled.length === 0 ? 'emptyWithDeployment' : pending ? 'different' : 'matchesRecord');
    const deploymentLabels = {
        emptyWithDeployment: '当前预设为空 · 游戏里仍有部署记录',
        different: '有待部署的变更',
        matchesRecord: '与上次部署记录一致',
        pending: '需要核对上次操作',
        blocked: '请先解决兼容性问题',
        migrationReview: '选择与迁入时不同 · 部署前需核对',
        recordOnly: '文件与记录相同 · 有记录可更新',
    };

    Object.assign(window, {
        volume_usage: {
            summary: '示例资料库的磁盘占用',
            library_label: state.empty ? '资料库 0 B' : '资料库 12.4 GB',
            other_label: '其他 94.6 GB',
            free_label: state.empty ? '可用 161.4 GB' : '可用 149.0 GB',
            library_share: state.empty ? 0 : 12.4 / 256, other_share: 94.6 / 256, available: true,
        },
        active_name: state.empty ? '默认' : active.name,
        last_deployed: state.empty ? '' : '日常作战',
        deployment_state: state.empty ? 'unbound' : deploymentState,
        deployment_label: state.empty ? '尚未选择游戏目录' : deploymentLabels[deploymentState],
        changed_mods: state.empty ? 0 : changedCount,
        settings_pending: state.settingsPending === true,
        can_launch: !state.loaderTeam && !state.empty && !pending && !state.problem,
        can_export: !state.empty && enabled.length > 0,
        can_clear_deployment: !state.empty,
        arsenal_found: true,
        pending_count: state.empty ? 0 : scenes.pending,
        has_loader: !!scenes.loaderName,
        loader_id: scenes.loaderId,
        loader_enabled: scenes.loaderEnabled,
        loader_name: scenes.loaderName,
        ...scenes.loaderPanel(),
        overlap_count: scenes.conflict ? 1 : 0,
        detail_overlap: !loaderDetail && scenes.conflict && ['hud', 'night'].includes(state.selected),
        total: state.empty ? 0 : mods.length,
        enabled_total: state.empty ? 0 : enabled.length,
        alphabetical: state.alphabetical,
        presets: state.empty ? [{ id: active.id, name: '默认', count: 0, active: true }] : presets.map(item => ({
            id: item.id, name: item.name, count: item.order.length - item.paused.size, active: item.id === state.profile,
        })),
        modules: visible.map(mod => {
            const index = order.indexOf(mod.id);
            const isEnabled = enabled.includes(mod.id);
            return {
                id: mod.id,
                name: mod.name,
                number: index < 0 ? '·' : String(index + 1).padStart(2, '0'),
                meta: scenes.loaderMeta(mod.id, isEnabled) ?? `${mod.files} 个文件`,
                enabled: isEnabled,
                selected: !loaderDetail && mod.id === state.selected,
                up: sortable && index > 0,
                down: sortable && index >= 0 && index + 1 < order.length,
            };
        }),
        selected_id: state.selectedLoader || state.selected,
        detail_loader_tab: loaderDetail?.tab ?? '',
        detail_loader_active: loaderDetail?.active ?? false,
        detail_name: loaderDetail?.name ?? selected?.name ?? (state.empty ? '尚未选择 MOD' : '没有匹配的 MOD'),
        detail_description: loaderDetail?.description ?? selected?.description ?? '右侧显示版本、可选内容和来源记录',
        detail_stats: loaderDetail?.stats ?? (selected ? `${selected.files} 个文件 · ${selected.size}` : ''),
        detail_build: loaderDetail?.build ?? (selected ? `${selected.name} · v${selected.version} · 1 个版本` : ''),
        detail_member: !loaderDetail && order.includes(state.selected),
        detail_changes: !loaderDetail && changed.includes(selected) ? '这项 MOD 有待部署的变更' : '',
        options: loaderDetail?.options ?? (state.selected === 'hud'
            ? hudOptions.map((item, i) => ({ ...item, conflict_mark: scenes.conflict && i < 2 })) : []),
    });
}

function setPage(window, page) {
    state.page = page;
    window.page = page;
    window.status = state.loaderTeam ? '实时预览 · 加载器协作演示 · 不用于部署' : previewStatus;
    window.issue = false;
    if (page === 'settings') settings.show(window);
    else window.tool_cards = scenes.cards(page);
}

function bind(window) {
    window.filter_changed = (query, filter) => {
        window.query = query;
        window.filter = filter;
        libraryView(window);
    };
    window.sort_changed = () => {
        state.alphabetical = !state.alphabetical;
        libraryView(window);
    };
    window.pick_profile = id => {
        state.profile = id;
        libraryView(window);
    };
    window.pick_mod = id => {
        if (id.startsWith('loader:')) return scenes.pickLoader(id);
        state.selectedLoader = '';
        state.selected = id;
        libraryView(window);
    };
    window.toggle_mod = (id, enabled) => {
        const { order, paused } = profile();
        if (enabled) {
            if (!order.includes(id)) order.push(id);
            paused.delete(id);
        } else {
            paused.add(id);
        }
        state.selected = id;
        libraryView(window);
    };
    window.move_mod = (id, offset) => {
        const ids = profile().order;
        const index = ids.indexOf(id);
        const next = index + offset;
        if (index >= 0 && next >= 0 && next < ids.length) {
            [ids[index], ids[next]] = [ids[next], ids[index]];
            state.selected = id;
            libraryView(window);
        }
    };
    window.toggle_option = (id, index) => {
        if (id.startsWith('loader:')) return scenes.toggleLoaderOption(id, index);
        if (id !== 'hud' || !hudOptions[index]) return;
        hudOptions[index].on = !hudOptions[index].on;
        optionsChanged();
        libraryView(window);
    };
    window.pick_variant = (id, index, variant) => {
        if (id !== 'hud' || !hudOptions[index]) return;
        hudOptions[index].variant = variant;
        optionsChanged();
        libraryView(window);
    };
    window.settings_filter = query => {
        window.settings_query = query;
        setPage(window, 'settings');
    };
    window.action = (command, parameter) => {
        if (window.dialog !== 'form') window.dialog = '';
        if (command === 'page') {
            setPage(window, parameter);
            return;
        }
        if (state.page === 'settings' && settings.action(window, command, parameter)) return;
        scenes.action(command, parameter);
    };
    window.form_filter = query => settings.filter(window, query);
    window.form_change = (key, value) => scenes.active ? scenes.change(key, value) : settings.change(window, key, value);
    window.form_step = (key, direction) => {
        if (!scenes.active) settings.step(window, key, direction);
    };
    window.form_shortcut = index => scenes.active ? scenes.shortcut(index) : settings.shortcut(window, index);
    window.form_folder = key => scenes.active ? scenes.folder(key) : settings.folder(window, key);
    window.form_finish = accept => {
        if (window.dialog !== 'form') {
            window.dialog = '';
            return;
        }
        if (scenes.active) scenes.finish(accept);
        else settings.finish(window, accept);
    };
}

function build(previous) {
    const window = {
        fitted_width: size[0],
        fitted_height: size[1],
        app_version: '0.4.0',
        ready: previous?.ready ?? true,
        can_default: previous?.can_default ?? false,
        setup_hint: previous?.setup_hint ?? '',
        loading: previous?.loading ?? false,
        deployment_progress: previous?.deployment_progress ?? '',
        deployment_count: previous?.deployment_count ?? '',
        drop_hover: previous?.drop_hover ?? false,
        status: previewStatus,
        query: previous?.query ?? '',
        filter: previous?.filter ?? 0,
        settings_query: previous?.settings_query ?? '',
        show_details: previous?.show_details ?? false,
        detail_notes: '',
        form_rows: [],
        form_shortcuts: [],
        form_searchable: false,
        form_query: '',
        dialog_title: '',
        dialog_accept: '',
        dialog_cancel: '',
        dialog_warning: '',
        tool_cards: [],
    };
    scenes.mount(window);
    bind(window);
    libraryView(window);
    setPage(window, state.page);
    window.dialog = previous?.dialog ?? '';
    if (window.dialog === 'form') {
        if (scenes.active) scenes.restore();
        else settings.restore(window);
    }
    return window;
}

function kebabCaseState(value) {
    if (Array.isArray(value)) return value.map(kebabCaseState);
    if (!value || typeof value !== 'object') return value;
    return Object.fromEntries(Object.entries(value)
        .filter(([, item]) => typeof item !== 'function')
        .map(([key, item]) => [key.replaceAll('_', '-'), kebabCaseState(item)]));
}

async function runHost(window) {
    const callbacks = new Map(Object.entries(window)
        .filter(([, fn]) => typeof fn === 'function')
        .map(([name, fn]) => [name.replaceAll('_', '-'), fn]));
    callbacks.set('preview-scene', () => window.action('examples', ''));
    callbacks.set('import-files', paths => {
        if (paths?.length) window.action('packages', '');
    });

    const write = (type, data) => process.stdout.write(JSON.stringify({ type, data }) + '\n');
    const publish = () => write('state', kebabCaseState(window));
    const input = createInterface({ input: process.stdin.setEncoding('utf8'), crlfDelay: Infinity });
    publishAsync = publish;
    publish();
    try {
        for await (const line of input) {
            if (!line.trim()) continue;
            const { event, args } = JSON.parse(line);
            if (event === 'shutdown' || event === 'close-window') {
                write('shutdown');
                break;
            }
            callbacks.get(event)?.(...args);
            publish();
        }
    } finally {
        input.close();
        process.stdin.pause();
        scenes.dispose();
    }
}

let current = build();
if (['loader-team', 'loader-detail'].includes(startScene)) scenes.action(startScene);

if (values.check) {
    function assertLoader(imported, enabled) {
        assert.equal(current.has_loader, imported);
        assert.equal(current.loader_enabled, enabled);
        assert.equal(current.loader_name, imported ? 'Mod Data Loader 3.6' : '');
    }

    function formField(key) {
        return Array.from(current.form_rows).find(row => row.key === key);
    }

    function formNotes() {
        return Array.from(current.form_rows).map(row => row.note).join('\n');
    }

    function modMeta(id) {
        return Array.from(current.modules).find(row => row.id === id).meta;
    }

    function openLoaderImport(main = false, addon = false) {
        current.action('loader', '');
        assert.equal(current.dialog_title, '导入主加载器');
        assert.equal(current.dialog_accept, '选择压缩包');
        current.form_finish(true);
        assert.equal(current.dialog_title, '检查导入内容');
        assert.equal(formField('loader-main').checked, false);
        assert.equal(formField('loader-addon').checked, false);
        if (main) current.form_change('loader-main', '1');
        if (addon) current.form_change('loader-addon', '1');
        current.form_finish(true);
        assert.equal(current.dialog_title, '确认入库');
        assert.match(formNotes(), new RegExp('· ' + ((main ? 2 : 0) + (addon ? 3 : 0)) + ' 个文件'));
    }

    function openExample(label) {
        current.action('examples', '');
        const options = current.form_rows[0].choices;
        const index = Array.from(options).indexOf(label);
        assert.notEqual(index, -1, label);
        current.form_change('scene', String(index));
        current.form_finish(true);
    }

    if (startScene === 'loader-team') {
        assert.equal(current.loader_primary, 'Boot 主用');
        assert.equal(current.active_name, '日常作战');
        openExample('模组库');
    }
    if (startScene === 'loader-detail') {
        assert.equal(current.detail_loader_tab, 'MDL3');
        assert.equal(current.detail_loader_active, true);
        assert.equal(current.options[1].on, false);
        openExample('主加载器 · 未导入');
    }
    assert.equal(current.fitted_width, size[0]);
    assert.equal(current.selected_id, 'hud');
    assert.equal(current.enabled_total, 2);
    current.toggle_mod('hud', false);
    assert.equal(current.enabled_total, 1);
    assert.equal(current.modules[0].number, '01');
    assert.equal(current.modules[0].enabled, false);
    current.move_mod('hud', 1);
    assert.equal(current.modules[1].id, 'hud');
    current.filter = 1;
    current.filter_changed('', 1);
    assert.equal(current.modules.length, 1);
    assert.equal(current.modules[0].id, 'night');
    assert.equal(current.selected_id, 'night');
    current.query = '无匹配的文本';
    current.filter_changed(current.query, 1);
    assert.equal(current.selected_id, '');
    current.query = '';
    current.filter = 0;
    current.filter_changed('', 0);
    current.pick_mod('hud');
    current.action('mod-updates', 'hud');
    assert.equal(current.dialog_title, '检查 MOD 更新');
    assert.equal(formField('nexus').text, '20017');
    current.form_finish(true);
    assert.match(formNotes(), /发现更新/);
    current.form_finish(true);
    current.pick_mod('radio');
    current.action('mod-updates', 'radio');
    current.form_change('github', 'Sample/Radio');
    current.form_change('nexus', '');
    current.form_shortcut(0);
    current.action('mod-updates', 'radio');
    assert.equal(formField('github').text, 'Sample/Radio');
    assert.equal(formField('nexus').text, '');
    current.form_finish(true);
    const updateHeadings = Array.from(current.form_rows).filter(row => row.kind === 'heading').map(row => row.label);
    assert.ok(updateHeadings.includes('GitHub') && !updateHeadings.includes('Nexus'));
    assert.match(formNotes(), /当前版本高于查询到的版本 · 2\.0\.0/);
    current.form_finish(true);
    current.pick_mod('hud');
    current.action('app-settings', '');
    assert.equal(current.dialog_title, '管理器设置');
    assert.equal(formField('check-prerelease').kind, 'toggle');
    assert.equal(formField('check-on-startup').index, 0);
    assert.equal(formField('auto-download').index, 1);
    current.form_change('check-on-startup', '1');
    current.form_change('auto-download', '0');
    assert.equal(formField('check-prerelease').index, 0);
    current.form_change('check-prerelease', '1');
    current.form_finish(false);
    current.action('app-settings', '');
    assert.equal(formField('check-prerelease').index, 0);
    current.form_finish(true);
    current.action('app-updates', '');
    assert.deepEqual(Array.from(current.form_rows).filter(row => row.kind === 'heading').map(row => row.label), ['DiveCrate', '正式版', '测试版']);
    assert.match(formNotes(), /发现更新 · v0\.5\.0-beta\.1/);
    current.form_finish(true);
    current.action('app-settings', '');
    assert.equal(formField('check-on-startup').index, 0);
    assert.equal(formField('auto-download').index, 1);
    current.form_change('check-on-startup', '1');
    current.form_change('auto-download', '0');
    current.form_change('check-prerelease', '1');
    current.form_finish(true);
    current.action('app-settings', '');
    assert.equal(formField('check-on-startup').index, 1);
    assert.equal(formField('auto-download').index, 0);
    current.form_finish(false);
    current.action('app-updates', '');
    assert.deepEqual(Array.from(current.form_rows).filter(row => row.kind === 'heading').map(row => row.label), ['DiveCrate', '正式版']);
    assert.doesNotMatch(formNotes(), /beta/);
    assert.deepEqual(Array.from(current.form_shortcuts), ['打开 GitHub']);
    current.form_shortcut(0);
    assert.match(current.status, /示例中已选择 GitHub 发布页/);
    current.toggle_option('hud', 0);
    current.pick_variant('hud', 3, 1);
    current.action('page', 'storage');
    current = build(current);
    assert.equal(current.selected_id, 'hud');
    assert.equal(current.options[0].on, false);
    assert.equal(current.options[3].variant, 1);
    assert.equal(current.page, 'storage');
    for (const dialog of ['profiles', 'import', 'about']) {
        current.dialog = dialog;
        current = build(current);
        assert.equal(current.dialog, dialog);
    }
    current.action('deploy', '');
    current = build(current);
    assert.equal(current.dialog, 'form');
    assert.equal(current.dialog_title, '部署到游戏预览');
    assert.equal(current.dialog_cancel, '取消');
    assert.equal(current.form_rows[0].kind, 'heading');
    current.form_shortcut(0);
    assert.equal(current.dialog_title, '变动文件明细');
    current.form_finish(false);
    assert.equal(current.dialog, '');
    assert.equal(current.pending_count, 3);
    assert.equal(current.arsenal_found, true);
    current.action('page', 'settings');
    const cards = current.tool_cards;
    const editable = cards.find(c => c.label === '查看设置');
    current.action(editable.command, editable.argument);
    assert.equal(current.form_searchable, true);
    current = build(current);
    assert.equal(current.dialog_accept, '保存更改');
    current.form_finish(false);
    current.action('examples', '');
    assert.equal(current.dialog_title, '界面示例');
    current.form_change('scene', '2');
    current.form_finish(true);
    assert.equal(current.total, 0);
    assertLoader(false, false);
    openLoaderImport();
    current.form_finish(true);
    assertLoader(true, false);
    assert.equal(current.total, 0);
    current.action('loader', '');
    current.form_change('loader', '1');
    current.form_finish(true);
    current.form_change('loader-main', '1');
    current.form_finish(true);
    assertLoader(true, true);
    assert.equal(current.can_export, false);
    current.action('export', '');
    current.form_finish(true);
    assert.doesNotMatch(formNotes(), /Mod Data Loader/);
    current.form_finish(false);
    current.action('page', 'storage');
    assert.match(current.tool_cards[0].body, /0 个 MOD/);
    assert.equal(current.volume_usage.library_share, 0);
    current.action('page', 'check');
    assert.equal(current.tool_cards[1].title, '还没有可检查的清单');
    current.action('examples', '');
    current.form_finish(true);
    assert.equal(current.total, 6);
    assertLoader(false, false);
    for (const [label, imported, enabled] of [
        ['主加载器 · 未导入', false, false],
        ['主加载器 · 已导入未启用', true, false],
        ['主加载器 · 已启用', true, true],
    ]) {
        openExample(label);
        assert.equal(current.page, 'library');
        assertLoader(imported, enabled);
    }
    for (const [i, expected] of ['pending', 'blocked', 'migrationReview', 'recordOnly'].entries()) {
        current.action('examples', '');
        current.form_shortcut(3);
        current.form_change('scene', String(i));
        current.form_finish(true);
        assert.equal(current.deployment_state, expected);
        if (expected === 'blocked') {
            current.action('page', 'check');
            current = build(current);
            assert.equal(current.tool_cards[2].command, 'loader');
            assertLoader(false, false);
            openLoaderImport(true);
            current = build(current);
            assert.equal(current.dialog_title, '确认入库');
            current.form_finish(false);
            assert.equal(current.dialog_title, '检查导入内容');
            assert.equal(formField('loader-main').checked, true);
            assert.equal(formField('loader-addon').checked, false);
            current.form_change('loader-addon', '1');
            current.form_finish(true);
            assert.match(formNotes(), /· 5 个文件/);
            current.form_finish(false);
            assert.equal(formField('loader-main').checked, true);
            assert.equal(formField('loader-addon').checked, true);
            current.form_finish(false);
            assertLoader(false, false);
            assert.equal(current.deployment_state, 'blocked');

            openLoaderImport(false, true);
            current.form_finish(true);
            assertLoader(true, false);
            assert.equal(current.deployment_state, 'blocked');
            current.action('loader', '');
            assert.equal(current.dialog_title, '管理主加载器');
            const selection = current.form_rows[1];
            assert.deepEqual(Array.from(selection.choices), ['不使用主加载器', 'Mod Data Loader 3.6']);
            assert.equal(selection.index, 0);
            current.form_change('loader', '1');
            current.form_finish(true);
            assert.equal(current.dialog_title, '核对主加载器');
            assert.equal(formField('loader-main').checked, false);
            assert.equal(formField('loader-addon').checked, true);
            current.form_change('loader-addon', '0');
            current.form_finish(true);
            assert.match(current.dialog_warning, /请先选内容，或只收藏这个包/);
            current.form_change('loader-addon', '1');
            current.form_finish(true);
            assert.match(current.dialog_warning, /请开启主加载器的主项/);
            assertLoader(true, false);
            assert.equal(current.deployment_state, 'blocked');
            current.form_change('loader-main', '1');
            current.form_finish(true);
            current = build(current);
            assertLoader(true, true);
            assert.notEqual(current.deployment_state, 'blocked');

            current.action('loader', '');
            assert.equal(current.form_rows[1].index, 1);
            current.form_change('loader', '0');
            current.form_finish(true);
            assert.equal(current.dialog_title, '停用主加载器？');
            current.form_finish(false);
            assertLoader(true, true);
            current.action('loader', '');
            current.form_change('loader', '0');
            current.form_finish(true);
            current.form_finish(true);
            assertLoader(true, false);
            assert.equal(current.deployment_state, 'blocked');
            current.action('loader', '');
            assert.equal(current.form_rows[1].index, 0);
            current.form_change('loader', '1');
            current.form_finish(true);
            assert.equal(formField('loader-main').checked, true);
            assert.equal(formField('loader-addon').checked, true);
            current.form_finish(false);
        }
    }
    current.action('examples', '');
    current.form_shortcut(3);
    current.form_change('scene', '4');
    current.form_finish(true);
    assert.equal(current.settings_pending, true);
    current.action('page', 'migration');
    current.action('arsenal-auto', '');
    current.form_finish(true);
    current.form_finish(true);
    current.form_finish(true);
    assert.ok(current.dialog_warning);
    current.form_change('skip', '1');
    current.form_finish(true);
    assert.equal(current.dialog_title, '迁入结果');
    current.form_finish(false);
    current.action('page', 'storage');
    current.action('verify-output', current.tool_cards[2].argument);
    current.form_finish(true);
    assert.equal(current.pending_count, 2);
    openExample('主加载器 · 未导入');
    current.pick_profile('daily');
    current.toggle_option('hud', 0);
    current.pick_variant('hud', 3, 0);
    assert.equal(current.deployment_state, 'matchesRecord');
    assert.equal(current.can_launch, true);
    openExample('主加载器 · 已启用');
    assert.equal(current.deployment_state, 'different');
    assert.equal(current.changed_mods, 1);
    assert.equal(current.can_launch, false);
    current.action('deployment-changes', '');
    assert.match(formNotes(), /Mod Data Loader 3\.6 · 主加载器 · 5 个文件/);
    current.form_finish(false);
    current.action('deploy-launch', '');
    assert.match(formNotes(), /文件：新增 8/);
    assert.match(formNotes(), /Mod Data Loader 3\.6 · 主加载器 · 5 个文件/);
    current.form_shortcut(0);
    assert.match(formNotes(), /Data Hub 0\.7\.5 · 3 个文件/);
    current.form_finish(false);
    current.action('export', '');
    current.form_finish(true);
    assert.match(formNotes(), /Mod Data Loader 3\.6 · 主加载器 · 5 个文件/);
    current.form_finish(false);
    const inspectedLoader = current.loader_id;
    assert.equal(current.selected_id, inspectedLoader);
    current.action('mod-updates', inspectedLoader);
    assert.equal(formField('github').text, 'Zer0TheObserver/MDL3-preview');
    current.form_finish(true);
    assert.match(formNotes(), /3\.6\.0-dev\.1/);
    current.form_finish(true);
    current.action('page', 'storage');
    current.action('loader-select', '停用');
    assert.equal(current.dialog, '');
    assertLoader(true, false);
    assert.equal(current.page, 'storage');
    assert.equal(current.selected_id, inspectedLoader);
    assert.equal(current.options[0].on, true);
    assert.equal(current.options[1].on, true);
    const disabledStatus = current.status;
    current.action('loader-select', '停用');
    assert.equal(current.status, disabledStatus);
    assert.equal(current.dialog, '');
    assertLoader(true, false);
    current.toggle_option(inspectedLoader, 0);
    assert.equal(current.options[0].on, false);
    assert.equal(current.options[1].on, true);
    current.action('loader-select', 'MDL3');
    assert.equal(current.dialog, '');
    assert.equal(current.page, 'storage');
    assert.equal(current.selected_id, inspectedLoader);
    assert.equal(current.options[0].on, true);
    assert.equal(current.options[1].on, true);
    assertLoader(true, true);
    const enabledStatus = current.status;
    current.action('loader-select', 'MDL3');
    assert.equal(current.status, enabledStatus);
    assert.equal(current.dialog, '');
    assertLoader(true, true);

    current.action('examples', '');
    assert.ok(!Array.from(current.form_rows[0].choices).includes('主加载器 · 协作演示'));
    current.form_finish(false);
    current.action('loader-team', '');
    assert.equal(current.selected_id, 'audio');
    assert.equal(current.detail_name, '补给计时器');
    assert.deepEqual(Array.from(current.loader_tabs), ['Boot', 'Chef', 'Bingus', '停用']);
    assert.equal(current.loader_index, 0);
    assert.equal(current.loader_primary, 'Boot 主用');
    assert.equal(current.loader_primary_note, '2 个 MOD');
    assert.equal(current.loader_assist, 'Chef 协助');
    assert.equal(current.loader_assist_note, '1 个 MOD');
    assert.equal(modMeta('audio'), 'Chef 协助');
    current.action('loader-info', 'assist');
    assert.equal(current.dialog, '');
    assert.equal(current.selected_id, 'loader:Chef');
    assert.equal(current.detail_loader_tab, 'Chef');
    assert.equal(current.detail_loader_active, false);
    assert.match(current.detail_description, /补给计时器/);
    current.pick_profile('night');
    assert.equal(current.loader_primary_note, '1 个 MOD');
    assert.equal(current.loader_assist, '');
    assert.equal(current.loader_assist_note, '未触发');
    current.action('loader-info', 'assist');
    assert.equal(current.dialog, '');
    assert.equal(current.selected_id, 'loader:Chef');
    current.pick_profile('photo');
    assert.equal(current.loader_primary_note, '0 个 MOD');
    assert.equal(current.enabled_total, 1);
    assert.equal(modMeta('light'), '独立');
    current.pick_profile('daily');
    current.toggle_mod('audio', false);
    assert.equal(current.loader_assist_note, '未触发');
    assert.equal(modMeta('audio'), '已停用');
    current.toggle_mod('audio', true);
    assert.equal(current.loader_assist_note, '1 个 MOD');
    current.action('loader-select', 'Chef');
    assert.equal(current.loader_primary, 'Chef 主用');
    assert.equal(current.loader_primary_note, '3 个 MOD');
    assert.equal(current.loader_assist, '');
    assert.equal(current.loader_assist_note, '未触发');
    assert.equal(modMeta('audio'), 'Chef');
    assert.equal(current.detail_loader_active, true);
    current.pick_mod('loader:Boot');
    assert.equal(current.detail_loader_tab, 'Boot');
    assert.equal(current.detail_loader_active, false);
    assert.equal(current.loader_primary, 'Chef 主用');
    current.action('loader-select', 'Bingus');
    assert.equal(current.loader_primary_note, '3 项未匹配');
    assert.equal(modMeta('audio'), '未匹配');
    current.action('loader-info', 'main');
    assert.equal(current.dialog, '');
    assert.equal(current.detail_loader_tab, 'Bingus');
    assert.equal(current.detail_loader_active, true);
    assert.match(current.detail_description, /未匹配[\s\S]*补给计时器/);
    current.action('loader-select', '停用');
    assert.equal(current.loader_primary, '已停用');
    assert.equal(current.loader_primary_note, '3 项未匹配');
    assert.equal(current.loader_enabled, false);
    assert.equal(modMeta('audio'), '已停用');
    current.action('loader-info', 'main');
    assert.equal(current.detail_loader_tab, 'Bingus');
    assert.equal(current.detail_loader_active, false);
    current = build(current);
    assert.equal(current.loader_index, 3);
    current.action('loader', '');
    assert.equal(current.dialog_title, '管理主加载器 · 协作演示');
    assert.equal(formField('team-loader').index, 3);
    current.form_change('team-loader', '0');
    current.form_finish(true);
    assert.equal(current.loader_primary, 'Boot 主用');
    for (const cmd of ['deploy-launch', 'restore-arsenal', 'progress', 'export']) {
        current.action(cmd, '');
        assert.equal(current.dialog_title, '加载器协作演示');
        assert.match(formNotes(), /仅用于展示界面/);
        assert.doesNotMatch(formNotes(), /Mod Data Loader/);
        current.form_finish(true);
    }
    const demoTotal = current.total;
    current.action('packages', '');
    current.form_finish(true);
    current.form_finish(true);
    assert.equal(current.dialog_title, '确认入库');
    current.form_change('enable', '1');
    current.form_finish(true);
    assert.equal(current.page, 'library');
    assert.equal(current.active_name, '日常作战');
    assert.equal(current.detail_name, '边境战术标记');
    assert.equal(current.total, demoTotal + 1);
    assert.equal(current.loader_primary, 'Boot 主用');
    assert.equal(current.loader_assist, 'Chef 协助');
    current.pick_profile('night');
    current.action('page', 'check');
    current.action('review-conflict', '');
    current.form_shortcut(1);
    assert.equal(current.page, 'library');
    assert.equal(current.active_name, '夜间任务');
    assert.equal(current.selected_id, 'night');
    assert.equal(current.show_details, true);
    assert.equal(current.total, demoTotal + 1);
    assert.equal(current.loader_primary, 'Boot 主用');
    current.action('page', 'migration');
    current.action('review-migration', '');
    assert.equal(current.dialog_accept, '接受并继续预览');
    current.form_finish(true);
    assert.equal(current.dialog_title, '加载器协作演示');
    assert.match(formNotes(), /仅用于展示界面/);
    assert.doesNotMatch(formNotes(), /MDL3|Mod Data Loader/);
    current.form_finish(true);
    current.action('use-migrated-profile', '');
    assert.equal(current.active_name, '边境巡逻');
    assert.equal(current.total, demoTotal + 1);
    assert.equal(current.loader_primary, 'Boot 主用');
    openExample('主加载器 · 已导入未启用');
    assertLoader(true, false);
    assert.equal(current.detail_loader_tab, 'MDL3');
    assert.equal(current.detail_loader_active, false);
    assert.equal(current.loader_tabs.length, 0);
    const audio = Array.from(current.modules).find(row => row.id === 'audio');
    assert.equal(audio.name, '命中音效');
    assert.equal(audio.meta, '5 个文件');
    current.action('loader-team', '');
    openExample('空资料库');
    assert.equal(current.total, 0);
    assert.equal(current.loader_tabs.length, 0);
    assertLoader(false, false);
    assert.equal(current.loader_id, '');
    assert.equal(current.detail_loader_tab, '');

    current.action('loader-detail', '');
    const standardId = current.loader_id;
    assert.ok(standardId);
    assert.equal(current.selected_id, standardId);
    assert.equal(current.detail_loader_tab, 'MDL3');
    assert.equal(current.detail_loader_active, true);
    assert.equal(current.detail_member, false);
    assert.equal(current.options[0].on, true);
    assert.equal(current.options[1].on, false);
    assert.ok(Array.from(current.modules).every(row => row.id !== standardId && !row.selected));
    current.toggle_option(standardId, 0);
    assert.equal(current.options[0].on, true);
    current.toggle_option(standardId, 1);
    assert.equal(current.options[1].on, true);
    assert.match(current.detail_stats, /5 \/ 5/);
    current.action('loader', '');
    current.form_finish(true);
    assert.equal(formField('loader-addon').checked, true);
    current.form_finish(false);
    current.query = '无匹配的文本';
    current.filter_changed(current.query, 0);
    assert.equal(current.modules.length, 0);
    current.pick_profile('daily');
    current = build(current);
    assert.equal(current.selected_id, standardId);
    assert.equal(current.options[1].on, true);
    current.query = '';
    current.filter_changed('', 0);
    current.action('export', '');
    current.form_finish(true);
    assert.match(formNotes(), /Mod Data Loader 3\.6 · 主加载器 · 5 个文件/);
    current.form_finish(false);
    current.action('versions', standardId);
    assert.deepEqual(Array.from(formField('version').choices), ['3.6 · 当前']);
    current.form_finish(true);
    current.action('rename-mod', standardId);
    current.form_change('name', '加载器 · 示例名称');
    current.form_finish(true);
    assert.equal(current.loader_name, '加载器 · 示例名称');
    assert.equal(current.detail_name, current.loader_name);
    assert.equal(current.loader_id, standardId);
    current.pick_mod('hud');
    assert.equal(current.detail_loader_tab, '');
    assert.equal(current.options[0].on, true);
    assert.equal(current.options[1].on, true);
    current.pick_mod(standardId);
    assert.equal(current.detail_loader_tab, 'MDL3');
    assert.equal(current.detail_name, '加载器 · 示例名称');
    scenes.dispose();
    console.log(`WPF preview scenarios OK (${size.join('×')})`);
} else {
    await runHost(current);
}
