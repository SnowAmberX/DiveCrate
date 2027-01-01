import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

test('preview host exchanges UTF-8 state, dispatches events and exits on shutdown', { timeout: 8000 }, async t => {
    const host = spawn(process.execPath, [fileURLToPath(new URL('./preview.mjs', import.meta.url)), '--host', '--compact'], {
        env: { ...process.env, DIVECRATE_PREVIEW_SCENE: '' },
        stdio: ['pipe', 'pipe', 'pipe'],
    });
    const closed = once(host, 'close');
    const messages = createInterface({ input: host.stdout })[Symbol.asyncIterator]();
    let errors = '';
    host.stderr.setEncoding('utf8').on('data', chunk => { errors += chunk; });
    t.after(() => { if (host.exitCode === null) host.kill(); });

    async function receive() {
        const { done, value } = await messages.next();
        assert.equal(done, false, errors);
        return JSON.parse(value);
    }

    async function send(event, ...args) {
        host.stdin.write(JSON.stringify({ event, args }) + '\n');
        return receive();
    }

    const initial = await receive();
    assert.equal(initial.type, 'state');
    assert.equal(initial.data['fitted-width'], 760);
    assert.equal(initial.data['selected-id'], 'hud');
    assert.equal(initial.data.modules[0].name, '全息作战界面');
    assert.equal(initial.data.options[0]['conflict-mark'], true);
    assert.equal(initial.data['volume-usage']['library-label'], '资料库 12.4 GB');

    const filtered = await send('filter-changed', '全息', 0);
    assert.equal(filtered.data.query, '全息');
    assert.deepEqual(filtered.data.modules.map(mod => mod.id), ['hud']);

    await send('action', 'page', 'settings');
    const settings = await send('settings-filter', '全息');
    assert.equal(settings.data['settings-query'], '全息');
    const editable = settings.data['tool-cards'].find(card => card.command === 'settings-panel');
    assert.ok(editable);
    const form = await send('action', editable.command, editable.argument);
    assert.equal(form.data['form-searchable'], true);
    assert.ok(form.data['form-rows'].every(row => 'group-pos' in row));
    await send('form-finish', false);

    const scene = await send('preview-scene');
    assert.equal(scene.data['dialog-title'], '界面示例');
    await send('form-finish', false);

    const imported = await send('import-files', ['D:/示例/不存在.zip']);
    assert.equal(imported.data['dialog-title'], '选择要检查的包');
    await send('form-finish', false);

    const progress = await send('action', 'progress');
    assert.equal(progress.data.loading, true);
    const next = await receive();
    assert.notEqual(next.data['deployment-progress'], progress.data['deployment-progress']);
    assert.equal(next.data.loading, true);

    assert.deepEqual(await send('shutdown'), { type: 'shutdown' });
    assert.deepEqual(await closed, [0, null]);
    assert.equal(errors, '');
});
