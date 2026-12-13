import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { StateStore, readState } from '../src/store.mjs';
import { WechatBridge, messageKey } from '../src/bridge.mjs';

const binding = { botId: 'bot-test', ownerId: 'owner-test', botToken: 'test-only-token',
  baseUrl: 'https://ilinkai.weixin.qq.com' };
const message = (id = '18446744073709551615', overrides = {}) => ({
  message_id: id, message_type: 1, message_state: 2, from_user_id: binding.ownerId,
  context_token: `context-${id}`, item_list: [{ type: 1, text_item: { text: '/run test' } }],
  ...overrides,
});

async function fixture(t, options = {}) {
  const home = await mkdtemp(join(tmpdir(), 'gld-wechat-bridge-'));
  const store = await StateStore.open(home);
  await store.save({ ...store.state, binding });
  const calls = [];
  const sent = [];
  const logs = [];
  const commands = {
    handle: async (text, session, context) => {
      calls.push({ text, session, context });
      return { text: '已受理', session };
    },
    pollJob: async (job) => ({ text: '等待审核', job: { ...job, state: 'awaiting_review' } }),
    ...options.commands,
  };
  const ilink = { sendText: async (body) => { sent.push(body); return { ret: 0 }; }, ...options.ilink };
  const bridge = new WechatBridge({ store, commands, ilink, now: () => 1_000_000,
    log: (...args) => logs.push(args) });
  t.after(async () => { await store.close(); await rm(home, { recursive: true, force: true }); });
  return { home, store, bridge, calls, sent, logs, commands, ilink };
}

test('only bound owner private complete messages reach GLD; cursor and inbox persist together', async (t) => {
  const f = await fixture(t);
  await f.bridge.receive({ get_updates_buf: 'cursor-1', msgs: [
    message('1', { from_user_id: 'stranger', context_token: 'stranger-secret' }),
    message('2', { group_id: 'group' }), message('3', { message_type: 2 }),
    message('4', { message_state: 1 }), message('18446744073709551615'),
  ] });
  const disk = await readState(f.home);
  assert.equal(disk.cursor, 'cursor-1');
  assert.equal(disk.inbox.length, 1);
  assert.equal(disk.inbox[0].messageId, '18446744073709551615');
  assert.equal(disk.inbox[0].status, 'pending');
  await f.bridge.drain();
  assert.equal(f.calls.length, 1);
  assert.equal(f.sent.length, 1);
  assert.equal(f.sent[0].to, binding.ownerId);
  assert.equal(f.sent[0].contextToken, 'context-18446744073709551615');
  assert.equal(f.calls[0].context.messageKey,
    messageKey(binding.botId, binding.ownerId, '18446744073709551615'));
});

test('replayed messages do not rerun after reopening the state directory', async (t) => {
  const f = await fixture(t);
  await f.bridge.receive({ get_updates_buf: 'cursor', msgs: [message()] });
  await f.bridge.drain();
  await f.store.close();
  const reopened = await StateStore.open(f.home);
  t.after(() => reopened.close());
  const bridge = new WechatBridge({ store: reopened, ilink: f.ilink, commands: f.commands });
  await bridge.recover();
  await bridge.receive({ get_updates_buf: '', msgs: [message()] });
  await bridge.drain();
  assert.equal(reopened.state.cursor, 'cursor');
  assert.equal(f.calls.length, 1);
  assert.equal(f.sent.length, 1);
});

test('failed inbox save does not advance cursor or invoke GLD', async (t) => {
  const f = await fixture(t);
  const originalSave = f.store.save.bind(f.store);
  f.store.save = async () => { throw new Error('disk full'); };
  await assert.rejects(f.bridge.receive({ get_updates_buf: 'lost', msgs: [message()] }));
  f.store.save = originalSave;
  assert.equal(f.store.state.cursor, '');
  assert.equal((await readState(f.home)).cursor, '');
  assert.equal(f.calls.length, 0);
});

test('processing and sending left by a crash become unknown and are never replayed', async (t) => {
  const f = await fixture(t);
  await f.bridge.receive({ msgs: [message('1'), message('2')] });
  await f.bridge.updateEntry(f.store.state.inbox[0].key, { status: 'processing' });
  await f.bridge.updateEntry(f.store.state.inbox[1].key, { status: 'sending', reply: 'old reply' });
  await f.bridge.recover();
  await f.bridge.drain();
  assert.deepEqual(f.store.state.inbox.map((entry) => entry.status), ['outcome_unknown', 'outcome_unknown']);
  assert.equal(f.calls.length, 0);
  assert.equal(f.sent.length, 0);
});

test('unknown outcomes survive normal receipt eviction and still block replay', async (t) => {
  const f = await fixture(t);
  const input = message('1');
  await f.bridge.receive({ msgs: [input] });
  await f.bridge.updateEntry(f.store.state.inbox[0].key, { status: 'outcome_unknown' });
  const completed = Array.from({ length: 300 }, (_, index) => ({
    key: `completed-${index}`, status: 'sent', createdAt: index,
  }));
  await f.store.save({ ...f.store.state, inbox: [...f.store.state.inbox, ...completed] });
  await f.bridge.receive({ msgs: [input], get_updates_buf: 'next' });
  await f.bridge.drain();
  assert.equal(f.store.state.inbox.length, 257);
  assert.equal(f.store.state.inbox[0].status, 'outcome_unknown');
  assert.equal(f.calls.length, 0);
});

test('unknown GLD result never retries the task; a separate notice tells owner to reconcile', async (t) => {
  let starts = 0;
  const f = await fixture(t, { commands: { handle: async () => {
    starts += 1;
    throw Object.assign(new Error('must not echo secret'), { code: 'MCP_OUTCOME_UNKNOWN', outcomeUnknown: true });
  } } });
  await f.bridge.receive({ msgs: [message()] });
  await f.bridge.drain();
  await f.bridge.drain();
  await f.bridge.receive({ msgs: [message()] });
  await f.bridge.drain();
  assert.equal(starts, 1);
  assert.equal(f.store.state.inbox[0].status, 'outcome_unknown');
  assert.equal(f.sent.length, 1);
  assert.match(f.sent[0].text, /结果未知/);
  assert.doesNotMatch(f.sent[0].text, /must not echo secret/);
});

test('a lost send reply is not resent, even after receive retries or recovery', async (t) => {
  let sends = 0;
  const f = await fixture(t, { ilink: { sendText: async () => {
    sends += 1;
    throw Object.assign(new Error('lost'), { code: 'TIMEOUT', outcomeUnknown: true });
  } } });
  await f.bridge.receive({ msgs: [message()] });
  await f.bridge.drain();
  await f.bridge.recover();
  await f.bridge.receive({ msgs: [message()] });
  await f.bridge.drain();
  assert.equal(sends, 1);
  assert.equal(f.calls.length, 1);
  assert.equal(f.store.state.inbox[0].status, 'outcome_unknown');
});

test('chunks preserve Unicode and persist each accepted part before sending the next', async (t) => {
  let f;
  const sizes = [];
  const longText = '😀'.repeat(8001);
  f = await fixture(t, { commands: { handle: async (_, session) => ({ text: longText, session }) },
    ilink: { sendText: async (body) => {
      sizes.push([...body.text].length);
      const disk = await readState(f.home);
      assert.equal(disk.inbox[0].status, 'sending');
      assert.equal(disk.inbox[0].nextChunk, sizes.length - 1);
      return { ret: 0 };
    } } });
  await f.bridge.receive({ msgs: [message()] });
  await f.bridge.drain();
  assert.deepEqual(sizes, [4000, 4000, 1]);
  assert.equal(f.store.state.inbox[0].status, 'sent');
  assert.equal(f.store.state.inbox[0].nextChunk, 3);
});

test('task return uses its original project and latest owner context after project switches', async (t) => {
  const polled = [];
  const f = await fixture(t, { commands: { pollJob: async (job) => {
    polled.push(job.workspaceId);
    return { text: 'Agent 已交回结果，等待审核', job: { ...job, state: 'awaiting_review' } };
  } } });
  await f.store.save({ ...f.store.state, session: { workspace: { id: 'project-b', name: 'B', kind: 'local' } },
    contextToken: 'latest-owner-context', jobs: [{ workspaceId: 'project-a', taskId: 'task-a', state: 'running' }] });
  await f.bridge.pollJobs();
  await f.bridge.drain();
  await f.bridge.pollJobs();
  assert.deepEqual(polled, ['project-a']);
  assert.equal(f.sent.length, 1);
  assert.equal(f.sent[0].contextToken, 'latest-owner-context');
  assert.match(f.sent[0].text, /等待审核/);
  assert.equal(f.store.state.session.workspace.id, 'project-b');
});

test('a dispatching job remains active and is polled for its result', async (t) => {
  const f = await fixture(t);
  const job = { workspaceId: 'project-a', taskId: 'task-a', state: 'dispatching' };
  await f.store.save({ ...f.store.state, jobs: [job] });
  await f.bridge.pollJobs();
  assert.deepEqual(f.store.state.jobs, [{ ...job, state: 'awaiting_review' }]);
  assert.equal(f.store.state.inbox[0].reply, '等待审核');
});

test('missing context or unsafe numeric message ID cannot start work', async (t) => {
  const f = await fixture(t);
  await f.bridge.receive({ msgs: [message('1', { context_token: '' }),
    message(18446744073709551615), message(undefined, { message_id: null })] });
  await f.bridge.drain();
  assert.equal(f.calls.length, 0);
  assert.equal(f.sent.length, 0);
  assert.equal(f.store.state.inbox.length, 1);
  assert.equal(f.store.state.inbox[0].error, 'CONTEXT_REQUIRED');
});

test('bot session expiration is persisted and stops delivery', async (t) => {
  const f = await fixture(t, { ilink: { sendText: async () => {
    throw Object.assign(new Error('expired'), { code: 'REAUTH_REQUIRED' });
  } } });
  await f.bridge.receive({ msgs: [message()] });
  await assert.rejects(f.bridge.drain(), { code: 'REAUTH_REQUIRED' });
  assert.equal((await readState(f.home)).reauthRequired, true);
});
