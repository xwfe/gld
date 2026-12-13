import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { login, main } from '../src/cli.mjs';
import { StateStore, readState } from '../src/store.mjs';

const confirmed = { status: 'confirmed', ilink_bot_id: 'bot', ilink_user_id: 'owner',
  bot_token: 'synthetic-bot-token', baseurl: 'https://ilinkai.weixin.qq.com' };

async function fixture(t, states) {
  const home = await mkdtemp(join(tmpdir(), 'gld-wechat-login-'));
  const store = await StateStore.open(home);
  const calls = [];
  const lines = [];
  const options = {
    output: (value) => lines.push(value), wait: async () => {},
    clientFactory: ({ baseUrl }) => ({
      createQr: async (body) => { calls.push({ action: 'qr', baseUrl, body });
        return { qrcode: 'synthetic-qrcode', qrcode_img_content: 'https://ilinkai.weixin.qq.com/login/test' }; },
      qrStatus: async (qr, params) => { calls.push({ action: 'status', baseUrl, qr, ...params }); return states.shift(); },
    }),
  };
  t.after(async () => { await store.close(); await rm(home, { recursive: true, force: true }); });
  return { home, store, calls, lines, options };
}

test('self login supports confirmed_but_need_verifycode, clears PIN after scanned, and saves credentials', async (t) => {
  const f = await fixture(t, [{ status: 'confirmed_but_need_verifycode' }, { status: 'scaned' }, confirmed]);
  await login(f.store, { ...f.options, ask: async () => '123456' });
  const statuses = f.calls.filter((call) => call.action === 'status');
  assert.equal(statuses[0].verifyCode, undefined);
  assert.equal(statuses[1].verifyCode, '123456');
  assert.equal(statuses[2].verifyCode, undefined);
  const state = await readState(f.home);
  assert.equal(state.binding.botToken, confirmed.bot_token);
  assert.equal(state.binding.ownerId, confirmed.ilink_user_id);
  assert.doesNotMatch(f.lines.join('\n'), /synthetic-bot-token|123456/);
});

test('login follows only official status redirects and refreshes expired QR a bounded number of times', async (t) => {
  const f = await fixture(t, [{ status: 'scaned_but_redirect', redirect_host: 'other.weixin.qq.com' },
    { status: 'expired' }, { status: 'need_verifycode' }, confirmed]);
  await login(f.store, { ...f.options, ask: async () => '1234' });
  assert.equal(f.calls.filter((call) => call.action === 'qr').length, 2);
  assert.ok(f.calls.some((call) => call.baseUrl === 'https://other.weixin.qq.com'));
  assert.deepEqual(f.calls.filter((call) => call.action === 'qr').map((call) => call.baseUrl),
    ['https://ilinkai.weixin.qq.com', 'https://ilinkai.weixin.qq.com']);
});

test('untrusted login origin and a different account preserve the previous binding', async (t) => {
  const f = await fixture(t, [{ ...confirmed, baseurl: 'https://attacker.invalid' }]);
  await assert.rejects(login(f.store, f.options));
  assert.equal(f.store.state.binding, null);
  const old = { botId: 'old-bot', ownerId: 'old-owner', botToken: 'old-token', baseUrl: confirmed.baseurl };
  await f.store.save({ ...f.store.state, binding: old });
  f.options.clientFactory = () => ({ createQr: async () => ({ qrcode: 'q', qrcode_img_content: 'test' }),
    qrStatus: async () => confirmed });
  await assert.rejects(login(f.store, f.options), { code: 'ACCOUNT_CHANGED' });
  assert.deepEqual((await readState(f.home)).binding, old);
});

test('already-bound and noninteractive PIN responses never save empty credentials', async (t) => {
  const f = await fixture(t, [{ status: 'binded_redirect' }]);
  await assert.rejects(login(f.store, f.options), { code: 'ALREADY_BOUND' });
  f.options.clientFactory = () => ({ createQr: async () => ({ qrcode: 'q', qrcode_img_content: 'test' }),
    qrStatus: async () => ({ status: 'need_verifycode' }) });
  await assert.rejects(login(f.store, f.options), { code: 'PIN_REQUIRED' });
  assert.equal((await readState(f.home)).binding, null);
});

test('status is usable while running, and neither it nor CLI parse errors disclose secrets', async (t) => {
  const f = await fixture(t, []);
  await f.store.save({ ...f.store.state, binding: { botId: 'bot', ownerId: 'owner',
    botToken: 'never-print-this-token', baseUrl: confirmed.baseurl }, contextToken: 'never-print-context' });
  const cli = fileURLToPath(new URL('../src/cli.mjs', import.meta.url));
  const status = spawnSync(process.execPath, [cli, 'status', '--home', f.home], { encoding: 'utf8' });
  assert.equal(status.status, 0, status.stderr);
  assert.equal(JSON.parse(status.stdout).bound, true);
  assert.doesNotMatch(status.stdout + status.stderr, /never-print/);
  const invalid = spawnSync(process.execPath, [cli, '--secret=never-print-this-token'], { encoding: 'utf8' });
  assert.equal(invalid.status, 1);
  assert.doesNotMatch(invalid.stdout + invalid.stderr, /never-print/);
});

const bridgeBinding = {
  botId: 'bot', ownerId: 'owner', botToken: 'synthetic-bot-token', baseUrl: confirmed.baseurl,
};
const mcpUrl = 'http://127.0.0.1:12345/mcp';
const mcpToken = 'gld_token_v1.' + 'a'.repeat(32) + '.' + Buffer.alloc(32).toString('base64url');

async function startupFixture(t, caller, state = {}) {
  const { home, store } = await fixture(t, []);
  await store.save({ ...store.state, binding: bridgeBinding, ...state });
  await store.close();
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    if (url !== mcpUrl) {
      calls.push(new URL(url).pathname);
      return new Response(null, { status: 403 });
    }
    const body = JSON.parse(options.body);
    calls.push(body.params?.name ?? body.method);
    if (body.method === 'notifications/initialized') return new Response(null, { status: 202 });
    const result = {
      initialize: { protocolVersion: '2025-06-18' },
      'tools/list': { tools: [{ name: 'list_workspaces' }] },
      'tools/call': { structuredContent: { caller, workspaces: [] } },
    }[body.method];
    return Response.json({ jsonrpc: '2.0', id: body.id, result });
  });
  const cli = (command, ...args) => main([command, '--home', home, ...args], {
    GLD_MCP_URL: mcpUrl, GLD_MCP_TOKEN: mcpToken, GLD_GRANT_ID: 'not-authenticated',
  });
  const bytes = () => readFile(join(home, 'state.json'), 'utf8');
  return { home, calls, cli, bytes };
}

test('run binds only the authenticated GLD grant before contacting WeChat', async t => {
  const f = await startupFixture(t, { kind: 'mcp', grant_id: 'actual-grant', credential: 'token' });
  const stderr = t.mock.method(console, 'error', () => {});
  await assert.rejects(f.cli('run'), { code: 'HTTP_403' });
  const state = await readState(f.home);
  assert.equal(state.gld?.grantId, 'actual-grant');
  assert.ok(Number.isSafeInteger(state.gld.boundAt));
  assert.ok(stderr.mock.calls.some(call => call.arguments[0] === '[wechat] gld_identity_bound'));
  assert.deepEqual(f.calls.slice(0, 5), ['initialize', 'notifications/initialized', 'tools/list',
    'list_workspaces', '/ilink/bot/msg/notifystart']);
  const stdout = t.mock.method(console, 'log', () => {});
  await f.cli('status');
  assert.equal(JSON.parse(stdout.mock.calls[0].arguments[0]).gldGrantId, 'actual-grant');
});

test('run accepts the same grant without rewriting state', async t => {
  const gld = { grantId: 'same-grant', boundAt: 123 };
  const f = await startupFixture(t, { kind: 'mcp', grant_id: gld.grantId }, { gld });
  const before = await f.bytes();
  await assert.rejects(f.cli('run'), { code: 'HTTP_403' });
  assert.ok(f.calls.includes('list_workspaces'));
  assert.ok(f.calls.includes('/ilink/bot/getupdates'));
  assert.equal(await f.bytes(), before);
});

test('run refuses another grant without polling or changing any state bytes', async t => {
  const f = await startupFixture(t, { kind: 'mcp', grant_id: 'new-grant' }, {
    gld: { grantId: 'old-grant', boundAt: 123 },
    inbox: [{ key: 'pending', status: 'pending', text: '/projects' }],
  });
  const before = await f.bytes();
  await assert.rejects(f.cli('run'), { code: 'GLD_IDENTITY_CHANGED' });
  assert.deepEqual(f.calls, ['initialize', 'notifications/initialized', 'tools/list', 'list_workspaces']);
  assert.equal(await f.bytes(), before);
});

test('run refuses GLD responses without an authenticated grant ID', async t => {
  const f = await startupFixture(t, undefined);
  const before = await f.bytes();
  await assert.rejects(f.cli('run'), { code: 'GLD_IDENTITY_UNAVAILABLE' });
  assert.deepEqual(f.calls, ['initialize', 'notifications/initialized', 'tools/list', 'list_workspaces']);
  assert.equal(await f.bytes(), before);
});

test('rebind requires explicit discard for active jobs and keeps transport receipts', async t => {
  const sent = { key: 'sent', status: 'sent' };
  const unknown = { key: 'unknown', status: 'outcome_unknown', error: 'EXECUTION_OUTCOME_UNKNOWN' };
  const pending = { key: 'pending', status: 'pending', text: '/projects' };
  const processing = { key: 'processing', status: 'processing', text: '/run previous grant' };
  const sending = { key: 'sending', status: 'sending', reply: 'previous reply' };
  const f = await startupFixture(t, { kind: 'mcp', grant_id: 'next-grant' }, {
    gld: { grantId: 'old-grant', boundAt: 123 },
    session: { workspace: { id: 'old-project' } },
    jobs: [{ taskId: 'active-task', state: 'waiting_local_approval' }, { taskId: 'old-task', state: 'succeeded' }],
    cursor: 'saved-cursor', contextToken: 'saved-context',
    inbox: [sent, pending, unknown, processing, sending],
  });
  const before = await f.bytes();
  await assert.rejects(f.cli('rebind-gld'), { code: 'ACTIVE_JOBS_REMAIN', message: /active-task/ });
  assert.equal(await f.bytes(), before);
  await f.cli('rebind-gld', '--discard-jobs');
  const state = await readState(f.home);
  assert.equal(state.gld.grantId, 'next-grant');
  assert.ok(state.gld.boundAt > 123);
  assert.deepEqual(state.session, {});
  assert.deepEqual(state.jobs, []);
  assert.deepEqual(state.binding, bridgeBinding);
  assert.equal(state.cursor, 'saved-cursor');
  assert.equal(state.contextToken, 'saved-context');
  const failed = { status: 'failed', error: 'GLD_IDENTITY_CHANGED' };
  const interrupted = { ...processing, status: 'outcome_unknown', error: 'EXECUTION_OUTCOME_UNKNOWN' };
  assert.deepEqual(state.inbox, [sent, { ...pending, ...failed }, unknown, interrupted, sending]);
  await assert.rejects(f.cli('run'), { code: 'HTTP_403' });
  const recoveredSending = { ...sending, status: 'outcome_unknown', error: 'SEND_OUTCOME_UNKNOWN' };
  assert.deepEqual((await readState(f.home)).inbox,
    [sent, { ...pending, ...failed }, unknown, interrupted, recoveredSending]);
  assert.equal(f.calls.filter(call => call === 'list_workspaces').length, 3,
    'The pending /projects did not make a GLD call under the new grant');
});

test('rebind to the same grant is a byte-for-byte no-op even with active jobs', async t => {
  const f = await startupFixture(t, { kind: 'mcp', grant_id: 'same-grant' }, {
    gld: { grantId: 'same-grant', boundAt: 123 },
    jobs: [{ taskId: 'running-task', state: 'running' }],
  });
  const before = await f.bytes();
  const stdout = t.mock.method(console, 'log', () => {});
  await f.cli('rebind-gld', '--discard-jobs');
  assert.match(stdout.mock.calls[0].arguments[0], /无需切换/);
  assert.equal(await f.bytes(), before);
  assert.deepEqual(f.calls, ['initialize', 'notifications/initialized', 'tools/list', 'list_workspaces']);
});
