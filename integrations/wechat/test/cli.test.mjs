import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { login } from '../src/cli.mjs';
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
