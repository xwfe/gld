import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { initialState, readState, StateStore, StoreError, unlockStore } from '../src/store.mjs';

async function directory(t) {
  const path = await mkdtemp(join(tmpdir(), 'gld-wechat-store-'));
  t.after(() => rm(path, { recursive: true, force: true }));
  return path;
}

const binding = {
  botId: 'test-bot',
  ownerId: 'test-owner',
  baseUrl: 'https://ilinkai.weixin.qq.com',
  botToken: 'synthetic-test-token',
};

test('initial state is independent and persists the cursor together with its inbox', async t => {
  const path = await directory(t);
  const first = initialState();
  first.inbox.push({ messageId: 'one' });
  assert.deepEqual(initialState().inbox, []);
  const store = await StateStore.open(path);
  assert.deepEqual(store.state, initialState());
  const next = {
    ...initialState(), binding, cursor: 'next-cursor',
    inbox: [{ id: '18446744073709551615', status: 'processing' }],
    jobs: [{ taskId: 'existing-task' }],
  };
  await store.save(next);
  next.cursor = 'changed-after-save';
  assert.equal(store.state.cursor, 'next-cursor');
  assert.equal((await readState(path)).cursor, 'next-cursor');
  await store.close();
  const reopened = await StateStore.open(path);
  assert.equal(reopened.state.binding.botToken, binding.botToken);
  assert.equal(reopened.state.inbox[0].status, 'processing');
  assert.equal(reopened.state.inbox[0].id, '18446744073709551615');
  assert.equal(reopened.state.jobs[0].taskId, 'existing-task');
  await reopened.close();
  assert.deepEqual(await readdir(path), ['state.json']);
});

test('readState does not create files or take the writer lock', async t => {
  const path = await directory(t);
  assert.deepEqual(await readState(join(path, 'missing')), initialState());
  assert.deepEqual(await readdir(path), []);
  const store = await StateStore.open(path);
  await store.save({ ...initialState(), cursor: 'read-while-running' });
  assert.equal((await readState(path)).cursor, 'read-while-running');
  await assert.rejects(StateStore.open(path), { code: 'STORE_LOCKED' });
  await store.close();
});

test('v1 migrates in memory and preserves transport state until the next save', async t => {
  const path = await directory(t);
  const original = { ...initialState(), version: 1, binding, cursor: 'old-cursor',
    session: { workspace: { id: 'old-project' } }, inbox: [{ key: 'old-receipt' }] };
  delete original.gld;
  const content = JSON.stringify(original);
  const statePath = join(path, 'state.json');
  await writeFile(statePath, content);
  const store = await StateStore.open(path);
  t.after(() => store.close());
  assert.deepEqual(store.state, { ...original, version: 2, gld: null });
  assert.equal(await readFile(statePath, 'utf8'), content);
  await store.save();
  assert.deepEqual(JSON.parse(await readFile(statePath, 'utf8')), store.state);
});

test('directory, state and lock are private on POSIX', { skip: process.platform === 'win32' }, async t => {
  const path = await directory(t);
  const store = await StateStore.open(path);
  await store.save({ ...initialState(), binding });
  assert.equal((await stat(path)).mode & 0o777, 0o700);
  assert.equal((await stat(join(path, '.lock'))).mode & 0o777, 0o600);
  assert.equal((await stat(join(path, 'state.json'))).mode & 0o777, 0o600);
  await store.save({ ...store.state, cursor: 'replacement' });
  assert.equal((await stat(join(path, 'state.json'))).mode & 0o777, 0o600);
  await store.close();
});

test('unlock refuses a live process and close is idempotent', async t => {
  const path = await directory(t);
  const store = await StateStore.open(path);
  await assert.rejects(unlockStore(path), { code: 'STORE_LOCK_ALIVE' });
  assert.deepEqual(await readdir(path), ['.lock']);
  await store.close();
  await store.close();
  assert.equal(await unlockStore(path), false);
  await assert.rejects(store.save(), { code: 'STORE_CLOSED' });
});

test('explicit unlock removes a verified dead process lock', async t => {
  const path = await directory(t);
  // Node accepts this positive PID; the OS has no process with the maximum signed PID.
  const pid = 2147483647;
  assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' });
  await writeFile(join(path, '.lock'), JSON.stringify({ pid, owner: 'dead-test-owner' }), { mode: 0o600 });
  assert.equal(await unlockStore(path), true);
  const store = await StateStore.open(path);
  await store.close();
});

test('corrupt state is preserved and a failed open releases its lock', async t => {
  const path = await directory(t);
  const corrupt = '{"botToken":"synthetic-secret-never-in-errors"';
  await writeFile(join(path, 'state.json'), corrupt);
  await assert.rejects(StateStore.open(path), error => {
    assert.ok(error instanceof StoreError);
    assert.equal(error.code, 'STORE_INVALID');
    assert.ok(!error.message.includes('synthetic-secret'));
    return true;
  });
  assert.equal(await readFile(join(path, 'state.json'), 'utf8'), corrupt);
  assert.deepEqual(await readdir(path), ['state.json']);
});

test('unsupported schema and malformed binding are rejected without replacement', async t => {
  const path = await directory(t);
  for (const [state, code] of [
    [{ ...initialState(), version: 3 }, 'STORE_VERSION'],
    [{ ...initialState(), binding: { botToken: 'synthetic-token' } }, 'STORE_INVALID'],
  ]) {
    const content = JSON.stringify(state);
    await writeFile(join(path, 'state.json'), content);
    await assert.rejects(StateStore.open(path), { code });
    assert.equal(await readFile(join(path, 'state.json'), 'utf8'), content);
  }
});

test('rejected save preserves the last committed in-memory and on-disk state', async t => {
  const path = await directory(t);
  const store = await StateStore.open(path);
  await store.save({ ...initialState(), cursor: 'committed' });
  await assert.rejects(store.save({ ...store.state, inbox: null }), { code: 'STORE_INVALID' });
  assert.equal(store.state.cursor, 'committed');
  assert.equal((await readState(path)).cursor, 'committed');
  await store.close();
});

test('save serializes snapshots and close does not remove another owner lock', async t => {
  const path = await directory(t);
  const store = await StateStore.open(path);
  await Promise.all([
    store.save({ ...initialState(), cursor: 'first' }),
    store.save({ ...initialState(), cursor: 'second' }),
  ]);
  assert.equal((await readState(path)).cursor, 'second');
  const foreign = JSON.stringify({ pid: process.pid, owner: 'different-owner' });
  await writeFile(join(path, '.lock'), foreign);
  await assert.rejects(store.save(), { code: 'STORE_LOCK_CHANGED' });
  await store.close();
  assert.equal(await readFile(join(path, '.lock'), 'utf8'), foreign);
});

test('unparseable locks are not deleted by unlock', async t => {
  const path = await directory(t);
  const content = 'not valid json';
  await writeFile(join(path, '.lock'), content);
  await assert.rejects(unlockStore(path), { code: 'STORE_LOCK_INVALID' });
  assert.equal(await readFile(join(path, '.lock'), 'utf8'), content);
});
