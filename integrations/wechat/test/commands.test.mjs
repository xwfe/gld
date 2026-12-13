import test from 'node:test';
import assert from 'node:assert/strict';
import { ChatCommands } from '../src/commands.mjs';
import { McpError } from '../src/mcp.mjs';

const project = { id: 'project-alpha', name: 'Alpha', kind: 'local' };
const initial = { workspace: project, taskId: 'old-task' };
const messageKey = 'a'.repeat(64);

function fixture(overrides = {}, options = {}) {
  const calls = [];
  const defaults = {
    list_workspaces: () => ({ workspaces: [project] }),
    workspace_context: () => ({ ok: true }),
    agents: () => ({ delegation: 'auto', agents: [{ name: 'codex', installed: true }] }),
    list: () => ({ tasks: [{ task_id: 'task-one', state: 'running' }] }),
    start: () => ({ task_id: 'task-one', state: 'running' }),
    status: () => ({ task_id: 'task-one', state: 'awaiting_review', recap: '修复已交回。', report: 'DO NOT DUMP', diff: 'DO NOT DUMP' }),
    stop: () => ({ task_id: 'task-one', state: 'stopped' }),
  };
  const handlers = { ...defaults, ...overrides };
  const client = {
    async callTool(name, args, options) {
      calls.push({ name, args, options });
      return handlers[name === 'agent_manage' ? args.action : name](args);
    },
  };
  return { commands: new ChatCommands(client, options), calls };
}

test('project selection requires a unique exact name or ID, resolves context and does not mutate input', async () => {
  const { commands, calls } = fixture();
  const snapshot = structuredClone(initial);
  const result = await commands.handle('/use Alpha', initial);
  assert.deepEqual(initial, snapshot);
  assert.deepEqual(result.session.workspace, project);
  assert.equal(result.session.taskId, undefined);
  assert.deepEqual(calls.map(item => item.args), [{}, { workspace: project.id }]);
  await assert.rejects(commands.handle('/use Al', initial), { code: 'PROJECT_NOT_FOUND' });
  const byId = await commands.handle('/use project-alpha', {});
  assert.equal(byId.session.workspace.id, project.id);
});

test('duplicate names require the exact ID and failed context never selects a project', async () => {
  const { commands } = fixture({
    list_workspaces: () => ({ workspaces: [project, { ...project, id: 'other' }] }),
  });
  await assert.rejects(commands.handle('/use Alpha', {}), { code: 'PROJECT_NOT_FOUND' });
  const rejected = fixture({
    workspace_context: () => { throw new McpError('MCP_FORBIDDEN', '当前授权拒绝。'); },
  });
  await assert.rejects(rejected.commands.handle('/use Alpha', initial), { code: 'MCP_FORBIDDEN' });
  assert.equal(initial.taskId, 'old-task');
});

test('every project tool carries the selected workspace and caller cancellation signal', async () => {
  const { commands, calls } = fixture();
  const signal = new AbortController().signal;
  for (const text of ['/agents', '/tasks', '/status task-one']) {
    await commands.handle(text, initial, { signal });
  }
  for (const call of calls) {
    assert.equal(call.name, 'agent_manage');
    assert.equal(call.args.workspace, project.id);
    assert.equal(call.options.signal, signal);
  }
});

test('execution is opt-in; plain messages show help until allowRun is enabled', async () => {
  const { commands, calls } = fixture();
  const plain = await commands.handle('修复这个项目', initial, { messageKey });
  assert.match(plain.text, /GLD 微信桥接/);
  await assert.rejects(commands.handle('/run 修复', initial, { messageKey }), { code: 'RUN_DISABLED' });
  await assert.rejects(commands.handle('/stop task-one', initial), { code: 'RUN_DISABLED' });
  assert.equal(calls.length, 0);
});

test('run and plain-message dispatch reuse the exact idempotency key and preserve input session', async () => {
  const { commands, calls } = fixture({}, { allowRun: true });
  const snapshot = structuredClone(initial);
  const first = await commands.handle('/run 修复测试', initial, { messageKey });
  const second = await commands.handle('修复测试', initial, { messageKey });
  assert.deepEqual(initial, snapshot);
  assert.equal(first.session.taskId, 'task-one');
  assert.deepEqual(first.job, { workspaceId: project.id, taskId: 'task-one', state: 'running' });
  assert.deepEqual(second.job, first.job);
  const starts = calls.filter(call => call.args.action === 'start');
  assert.equal(starts.length, 2);
  for (const { args } of starts) assert.deepEqual(args, {
    workspace: project.id, action: 'start', agent: 'codex', prompt: '修复测试', client_request_id: messageKey,
  });
  assert.ok(!calls.some(call => ['approve', 'review'].includes(call.args.action)));
});

test('missing message identity cannot dispatch, and stop always requires an explicit task ID', async () => {
  const { commands, calls } = fixture({}, { allowRun: true });
  await assert.rejects(commands.handle('/run 修复测试', initial), { code: 'MESSAGE_KEY_REQUIRED' });
  await assert.rejects(commands.handle('/stop', initial), { code: 'TASK_ID_REQUIRED' });
  assert.equal(calls.length, 0);
  const result = await commands.handle('/stop task-one', initial);
  assert.equal(result.job.state, 'stopped');
  assert.deepEqual(calls[0].args, { workspace: project.id, action: 'stop', task_id: 'task-one' });
});

test('revoked selection, native nodes and CCNM remotes never start a local Agent', async () => {
  for (const current of [null, { ...project, kind: 'node' }, { ...project, kind: 'remote' }]) {
    const { commands, calls } = fixture({
      list_workspaces: () => ({ workspaces: current ? [current] : [] }),
    }, { allowRun: true });
    await assert.rejects(commands.handle('/run 修复', initial, { messageKey }), {
      code: current ? 'REMOTE_AGENT_UNSUPPORTED' : 'PROJECT_NOT_FOUND',
    });
    assert.ok(!calls.some(call => call.args.action === 'start'));
  }
});

test('project delegation and allowed Agent are checked before dispatch', async () => {
  for (const profiles of [
    { delegation: 'off', agents: [{ name: 'codex', installed: true }] },
    { delegation: 'auto', agents: [{ name: 'claude', installed: true }] },
  ]) {
    const { commands, calls } = fixture({ agents: () => profiles }, { allowRun: true });
    await assert.rejects(commands.handle('/run 修复', initial, { messageKey }), {
      code: profiles.delegation === 'off' ? 'AGENT_DELEGATION_OFF' : 'AGENT_NOT_AVAILABLE',
    });
    assert.ok(!calls.some(call => call.args.action === 'start'));
  }
});

test('PATH detection does not prevent an allowed Agent from reaching GLD approval or execution', async () => {
  for (const delegation of ['ask', 'auto']) {
    const state = delegation === 'ask' ? 'waiting_local_approval' : 'running';
    const { commands, calls } = fixture({
      agents: () => ({ delegation, agents: [{ name: 'codex', installed: false }] }),
      start: () => ({ task_id: 'task-one', state }),
    }, { allowRun: true });
    const result = await commands.handle('/run 修复', initial, { messageKey });
    assert.equal(result.job.state, state);
    assert.equal(calls.filter(call => call.args.action === 'start').length, 1);
  }
});

test('waiting_local_approval and awaiting_review remain approval/review states', async () => {
  const pending = fixture({ start: () => ({ task_id: 'task-one', state: 'waiting_local_approval' }) }, { allowRun: true });
  const started = await pending.commands.handle('/run 修复', initial, { messageKey });
  assert.match(started.text, /等待本机批准/);
  assert.match(started.text, /不会代为批准/);
  const { commands } = fixture();
  const result = await commands.handle('/status', initial);
  assert.match(result.text, /等待审核/);
  assert.ok(!result.text.includes('完成'));
  assert.ok(!result.text.includes('DO NOT DUMP'));
});

test('dispatching status shows that the Agent is being launched', async () => {
  const { commands } = fixture({ status: () => ({ task_id: 'task-one', state: 'dispatching' }) });
  const result = await commands.handle('/status', initial);
  assert.match(result.text, /派发中/);
});

test('polling uses the job workspace even after the selected chat project changes', async () => {
  const { commands, calls } = fixture();
  const result = await commands.pollJob({ workspaceId: 'original-project', taskId: 'task-one', state: 'running' });
  assert.deepEqual(calls[0].args, { workspace: 'original-project', action: 'status', task_id: 'task-one' });
  assert.equal(result.job.workspaceId, 'original-project');
  assert.equal(result.job.state, 'awaiting_review');
  assert.match(result.text, /修复已交回/);
});

test('unknown write outcomes and revoked polling propagate without retries', async () => {
  const unknown = new McpError('MCP_TRANSPORT_ERROR', '结果未知。', { outcomeUnknown: true });
  const { commands, calls } = fixture({ start: () => { throw unknown; } }, { allowRun: true });
  await assert.rejects(commands.handle('/run 修复', initial, { messageKey }), error => error === unknown);
  assert.equal(calls.filter(call => call.args.action === 'start').length, 1);
  const revoked = fixture({ status: () => { throw new McpError('MCP_UNAUTHORIZED', '授权失效。'); } });
  await assert.rejects(revoked.commands.pollJob({ workspaceId: project.id, taskId: 'task-one' }), { code: 'MCP_UNAUTHORIZED' });
  assert.equal(revoked.calls.length, 1);
});

test('projects and task lists are concise and missing project selection is explicit', async () => {
  const { commands } = fixture();
  assert.match((await commands.handle('/projects')).text, /Alpha \[local\]/);
  assert.match((await commands.handle('/tasks', initial)).text, /task-one/);
  await assert.rejects(commands.handle('/agents', {}), { code: 'NO_WORKSPACE' });
});
