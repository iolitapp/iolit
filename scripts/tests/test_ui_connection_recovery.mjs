// Run the actual Svelte store with a fake transport, without a browser or daemon.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import ts from 'typescript';
import { compileModule } from 'svelte/compiler';

const root = path.resolve(import.meta.dirname, '../..');
await fs.mkdir(path.join(root, 'work'), { recursive: true });
const dir = await fs.mkdtemp(path.join(root, 'work/.connection-test-'));
try {
  const source = await fs.readFile(path.join(root, 'ui/src/store.svelte.ts'), 'utf8');
  const transpile = (text) => ts.transpileModule(text, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  }).outputText;
  const js = transpile(source)
    .replace("'./codes'", "'./codes.mjs'")
    .replace(/from ['"]\.\/api['"]/g, "from './api.mjs'")
    .replace(/from ['"]@tauri-apps\/plugin-dialog['"]/g, "from './dialog.mjs'");
  const codes = await fs.readFile(path.join(root, 'ui/src/codes.ts'), 'utf8');
  await fs.writeFile(path.join(dir, 'codes.mjs'), transpile(codes));
  const compiled = compileModule(js, { filename: 'store.svelte.js', generate: 'client' });
  await fs.writeFile(path.join(dir, 'store.mjs'), compiled.js.code);
  await fs.writeFile(path.join(dir, 'dialog.mjs'), 'export const save = async () => null;');
  await fs.writeFile(path.join(dir, 'api.mjs'), `
    export const native = true;
    export let tauri = false, web = true;
    export function useDesktop() { tauri = true; web = false; }
    export const mock = { error: null, reply: { service: { installed: true }, operation: { busy: false, results: [] } } };
    export async function api(command) {
      if (mock.error) throw mock.error;
      if (command === 'reset_windivert') { mock.resets++; return mock.result; }
      if (command === 'doctor') return { checks: [{ name: 'WinDivert', ok: true }] };
      return mock.reply;
    }
  `);
  const { mock, useDesktop } = await import(pathToFileURL(path.join(dir, 'api.mjs')).href);
  const { app } = await import(pathToFileURL(path.join(dir, 'store.mjs')).href);
  mock.error = 'Router unavailable';
  await app.refresh();
  assert.equal(app.visibleError, 'Router unavailable');
  app.dismissError();
  await app.refresh();
  assert.equal(app.visibleError, '', 'the same connection failure stays dismissed');
  mock.error = 'Network changed';
  await app.refresh();
  assert.equal(app.visibleError, 'Network changed');
  mock.error = null;
  await app.refresh();
  assert.equal(app.visibleError, '', 'successful polling must remove stale connection error');
  app.error = 'Strategy rejected';
  mock.error = 'Router unavailable';
  await app.refresh();
  mock.error = null;
  await app.refresh();
  assert.equal(app.visibleError, 'Strategy rejected', 'poll recovery must preserve action errors');
  // Even identical text must not confuse an action failure with a poll failure.
  app.error = 'Router unavailable';
  mock.error = 'Router unavailable';
  await app.refresh();
  mock.error = null;
  await app.refresh();
  assert.equal(app.visibleError, 'Router unavailable');
  app.dismissError();
  assert.equal(app.visibleError, '');

  // The host can report a temporarily missing service during a restart.
  const realNow = Date.now;
  let now = 100_000;
  Date.now = () => now;
  try {
    const running = mock.reply;
    const missing = { ...running, service: { installed: false } };
    app.error = 'Action failed';
    mock.error = 'Host offline';
    await app.refresh();
    assert.equal(app.visibleError, 'Host offline');
    mock.error = null;
    mock.reply = missing;
    await app.refresh();
    assert.equal(app.reconnecting, true);
    assert.equal(app.installed, true);
    assert.equal(app.visibleError, 'Action failed', 'a response clears only the transport error');
    now += 9_999;
    await app.refresh();
    assert.equal(app.reconnecting, true);
    mock.reply = running;
    await app.refresh();
    assert.equal(app.reconnecting, false);
    assert.equal(app.installed, true);

    // A second outage gets a new grace period, then exposes the missing state.
    now += 1;
    mock.reply = missing;
    await app.refresh();
    assert.equal(app.reconnecting, true);
    now += 10_000;
    await app.refresh();
    assert.equal(app.reconnecting, false);
    assert.equal(app.installed, false);
    assert.equal(app.visibleError, 'Action failed');
  } finally {
    Date.now = realNow;
  }
  mock.resets = 0;
  const failure = 'Служба отключена. [WD-DISABLED]';
  mock.reply = { service: { installed: true, platform: 'windows' }, operation: { busy: false, results: [], error: failure } };
  await app.refresh();
  await app.resetDriver();
  assert.equal(mock.resets, 0, 'router cannot reset a driver');
  useDesktop();
  for (const platform of ['macos', 'linux']) {
    app.data.service.platform = platform;
    await app.resetDriver();
    assert.equal(mock.resets, 0);
  }
  app.data.service.platform = 'windows';
  app.error = failure;
  mock.result = false;
  await app.resetDriver();
  assert.equal(mock.resets, 1);
  assert.equal(app.visibleError, failure);
  assert.equal(app.operation.error, failure);
  assert.equal(app.doctorRan, false);
  mock.error = 'Helper missing';
  await app.resetDriver();
  assert.equal(app.visibleError, 'Helper missing');
  assert.equal(app.busy, false);
  mock.error = null;
  mock.result = true;
  await Promise.all([app.resetDriver(), app.resetDriver()]);
  assert.equal(mock.resets, 2, 'only one concurrent request');
  await app.refresh();
  assert.equal(app.visibleError, '');
  assert.equal(app.operation.error, null);
  assert.match(app.notice, /WinDivert/);
  assert.equal(app.doctorChecks[0].ok, true);
  assert.equal(app.busy, false);
  await app.selectStrategy();
  assert.equal(app.operation.error, failure, 'a new failure with the same code stays visible');
  mock.reply.operation.error = 'Driver in use [WD-BUSY]';
  await app.refresh();
  await app.resetDriver();
  assert.equal(app.operation.error, null);
  mock.reply.operation.error = 'DNS failure [DNS-SECURE]';
  await app.refresh();
  await app.resetDriver();
  assert.equal(app.operation.error, mock.reply.operation.error);
  const warning = 'nfqws завершился: exit status: 0';
  const notice = 'Все проверенные соединения доступны без обхода. Исходная настройка сохранена.';
  mock.reply = {
    service: { installed: true, running: true, warnings: [warning, 'Other'], secure_dns: { enabled: false } },
    operation: { busy: false, notice, results: [{ id: 'youtube', ok: true, warning: 'DNS' }] },
    health: { checked_at: 1, broken: ['discord'] },
    app: { available: '0.7.2', installing: false },
  };
  await app.refresh();
  app.dismissed.warnings.push(warning);
  app.dismissed.operation = app.dismissed.dns = app.dismissed.health = app.dismissed.update = true;
  app.page = 'settings';
  mock.reply = structuredClone(mock.reply);
  mock.reply.health.checked_at++;
  mock.reply.operation.results[0].latency_ms = 25;
  mock.reply.service.warnings.reverse();
  await app.refresh();
  app.page = 'overview';
  assert.deepEqual([...app.visibleWarnings], ['Other']);
  assert.equal(app.operation.notice, null);
  assert.equal(app.operation.results.length, 1);
  assert.equal(app.data.operation.notice, notice);
  assert.ok(app.dismissed.dns && app.dismissed.health && app.dismissed.update);

  mock.reply = structuredClone(mock.reply);
  mock.reply.service.warnings = [];
  mock.reply.health.broken = ['youtube'];
  mock.reply.app.available = '0.7.3';
  mock.reply.operation.winner = 'composite';
  await app.refresh();
  assert.equal(app.operation.winner, 'composite');
  assert.equal(app.dismissed.health, false);
  assert.equal(app.dismissed.update, false);
  assert.equal(app.dismissed.dns, true);
  mock.reply = structuredClone(mock.reply);
  mock.reply.service.warnings.push(warning);
  app.dismissed.operation = true;
  await app.selectStrategy();
  assert.deepEqual([...app.visibleWarnings], [warning], 'a recurring warning is a new event');
  assert.equal(app.operation.winner, 'composite', 'another selection may have the same outcome');
  assert.equal(app.dismissed.dns, false);
  console.log('Notification dismissal, refresh and recurrence: OK');
  console.log('WinDivert recovery: OK');
  console.log('Connection recovery and action-error preservation: OK');
} finally {
  await fs.rm(dir, { recursive: true, force: true });
}
