import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { tmpdir } from 'node:os';
import { isAbsolute, join } from 'node:path';
import test from 'node:test';
import { WechatBridge } from '../src/bridge.mjs';
import { main } from '../src/cli.mjs';
import { ChatCommands } from '../src/commands.mjs';
import { ILinkClient, OFFICIAL_ORIGIN } from '../src/ilink.mjs';
import { McpClient } from '../src/mcp.mjs';
import { StateStore, readState } from '../src/store.mjs';

// 与 crates/cli/tests/common/env.rs 一致，避开系统临时端口池和 GLD 的默认端口段。
async function freePort() {
  for (let attempt = 0; attempt < 12000; attempt += 1) {
    const port = 20000 + ((process.pid + attempt) % 12000);
    if (port >= 28700 && port <= 28899) continue;
    const unused = await new Promise(resolve => {
      const socket = createConnection({ host: '127.0.0.1', port });
      const done = value => { socket.destroy(); resolve(value); };
      socket.once('connect', () => done(false));
      socket.once('error', error => done(error.code === 'ECONNREFUSED'));
      socket.setTimeout(200, () => done(false));
    });
    if (unused) return port;
  }
  throw new Error('No isolated test port is available');
}

test('real GLD dynamic AllProjects bridge, readonly enforcement, rotation and revocation', { timeout: 120000 }, async t => {
  const binary = process.env.GLD_TEST_BIN;
  assert.ok(typeof binary === 'string' && isAbsolute(binary),
    'GLD_TEST_BIN must explicitly name an absolute test binary; no running daemon is used by default');

  const root = await mkdtemp(join(tmpdir(), 'gw-'));
  const home = join(root, 'h');
  const project = join(root, 'p');
  const futureProject = join(root, 'p2');
  const bridgeHome = join(root, 'w');
  await Promise.all([mkdir(home), mkdir(project)]);
  const env = { ...process.env, GLD_HOME: home, NO_COLOR: '1' };
  for (const key of ['GLD_WORKSPACE', 'TUNNEL_TOKEN', 'CONTROL_PLANE_API_KEY', 'GLD_MCP_URL', 'GLD_MCP_TOKEN', 'GLD_WECHAT_HOME']) {
    delete env[key];
  }
  let started = false;
  let store;

  function execute(args) {
    return new Promise(resolve => {
      execFile(binary, args, { cwd: project, env, timeout: 20000, maxBuffer: 2 * 1024 * 1024 },
        (error, stdout) => resolve({ success: !error, stdout }));
    });
  }

  async function cli(args) {
    const result = await execute(args);
    // 签发命令 stdout 含一次性凭据，断言失败也不把整份输出打到测试日志。
    assert.ok(result.success, 'Isolated GLD CLI failed: ' + args.slice(0, 3).join(' '));
    return result.stdout;
  }

  async function json(args) {
    const output = await cli(['--json', ...args]);
    try { return JSON.parse(output); } catch {
      throw new Error('Isolated GLD CLI returned invalid JSON');
    }
  }

  t.after(async () => {
    const results = await Promise.allSettled([
      store?.close(),
      execute(['daemon', 'stop', '--force', '--wait', '5']),
    ]);
    const stopped = results[1].status === 'fulfilled' && results[1].value.success;
    if (started && !stopped) throw new Error('Isolated test daemon did not stop; its temporary state was retained');
    await rm(root, { recursive: true, force: true });
    assert.equal(results[0].status, 'fulfilled', 'Bridge state did not close cleanly');
  });

  await writeFile(join(project, 'marker.txt'), 'isolated-wechat-project\n');
  await cli(['add', '.', '--name', 'wechat-fixture']);
  const port = await freePort();
  await cli(['upgrade', '--port', String(port), '--auth', 'oauth']);
  started = true;
  await cli(['start']);

  const issued = await json(['grant', 'add', 'wechat-test-reader', '--ttl', '1h']);
  assert.ok(/^gld_token_v1\.[0-9a-f]{32}\.[A-Za-z0-9_-]{43}$/.test(issued.secret),
    'CLI did not issue an API token');
  assert.deepEqual(issued.grant.scope, { kind: 'all_projects' },
    'Omitting projects must issue a dynamic AllProjects grant');
  assert.equal(issued.grant.permissions.write, false, 'Fixture must use a readonly grant');
  const endpoint = 'http://127.0.0.1:' + port + '/mcp';
  const transport = [];
  const startupReplies = [];
  const nativeFetch = globalThis.fetch;
  let startupMessage;
  let startupPolls = 0;
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    if (url === endpoint) return nativeFetch(url, options);
    const target = new URL(url);
    assert.equal(target.origin, OFFICIAL_ORIGIN);
    switch (target.pathname) {
      case '/ilink/bot/msg/notifystart':
      case '/ilink/bot/msg/notifystop':
        return Response.json({ ret: 0 });
      case '/ilink/bot/getupdates':
        startupPolls += 1;
        if (startupMessage) {
          const message = startupMessage;
          startupMessage = undefined;
          return Response.json({ ret: 0, get_updates_buf: 'rebound-cursor', msgs: [message] });
        }
        return new Response(null, { status: 403 });
      case '/ilink/bot/sendmessage':
        startupReplies.push(JSON.parse(options.body).msg.item_list[0].text_item.text);
        return Response.json({ ret: 0 });
      default:
        throw new Error('Unexpected synthetic iLink request');
    }
  });
  const bridgeCli = (command, token) => main([command, '--home', bridgeHome], {
    GLD_MCP_URL: endpoint, GLD_MCP_TOKEN: token,
  });
  async function runUntilPolled(token) {
    const before = startupPolls;
    await assert.rejects(bridgeCli('run', token), { code: 'HTTP_403' });
    assert.ok(startupPolls > before, 'The bridge must get past the GLD check and poll WeChat');
  }

  const liveFetch = async (url, options) => {
    assert.equal(url, endpoint, 'MCP test traffic must stay on the isolated loopback server');
    const request = JSON.parse(options.body);
    const response = await fetch(url, options);
    transport.push({
      method: request.method, tool: request.params?.name,
      workspace: request.params?.arguments?.workspace, status: response.status,
    });
    return response;
  };
  const original = new McpClient({ url: endpoint, token: issued.secret, fetchImpl: liveFetch });
  await original.initialize();
  const listed = await original.callTool('list_workspaces', {});
  assert.equal(listed.workspaces.length, 1);
  assert.equal(listed.workspaces[0].name, 'wechat-fixture');
  const projectId = listed.workspaces[0].id;
  assert.ok(typeof projectId === 'string' && projectId.length > 0);
  assert.equal(original.tools.has('agent_manage'), false,
    'Readonly GLD discovery must not advertise Agent execution');

  const inbound = [];
  const outbound = [];
  let messageId = 0;
  const ilink = new ILinkClient({
    token: 'synthetic-wechat-token',
    fetchImpl: async (url, options) => {
      assert.equal(new URL(url).origin, OFFICIAL_ORIGIN);
      const request = JSON.parse(options.body);
      if (new URL(url).pathname === '/ilink/bot/getupdates') {
        assert.equal(request.get_updates_buf, store.state.cursor);
        assert.ok(inbound.length > 0, 'The test must queue an inbound WeChat batch');
        return Response.json(inbound.shift());
      }
      assert.equal(new URL(url).pathname, '/ilink/bot/sendmessage');
      assert.equal(request.msg.to_user_id, 'fixture-owner@im.wechat');
      assert.equal(request.msg.context_token, 'synthetic-context');
      outbound.push(request.msg.item_list[0].text_item.text);
      return Response.json({ ret: 0, message_id: 'synthetic-send-' + outbound.length });
    },
  });

  store = await StateStore.open(bridgeHome);
  await store.save({ ...store.state, binding: {
    botId: 'fixture-bot', ownerId: 'fixture-owner@im.wechat',
    botToken: 'synthetic-wechat-token', baseUrl: OFFICIAL_ORIGIN,
  } });
  await store.close();
  await runUntilPolled(issued.secret);
  const initialGld = (await readState(bridgeHome)).gld;
  assert.equal(initialGld?.grantId, issued.grant.id, 'Startup must bind the real authenticated grant ID');
  store = await StateStore.open(bridgeHome);
  const bridge = new WechatBridge({
    store, ilink,
    commands: new ChatCommands(original, { agent: 'wechat-test-agent-never-installed', allowRun: true }),
  });
  async function chat(text) {
    messageId += 1;
    const before = outbound.length;
    inbound.push({
      ret: 0, get_updates_buf: 'cursor-' + messageId,
      msgs: [{
        message_id: String(messageId), message_type: 1, message_state: 2,
        from_user_id: 'fixture-owner@im.wechat', context_token: 'synthetic-context',
        item_list: [{ type: 1, text_item: { text } }],
      }],
    });
    await bridge.receive(await ilink.getUpdates(store.state.cursor));
    await bridge.drain();
    assert.equal(store.state.cursor, 'cursor-' + messageId);
    assert.equal(outbound.length, before + 1, 'Bridge must produce exactly one text reply');
    return outbound.at(-1);
  }

  const projectsReply = await chat('/projects');
  assert.ok(projectsReply.includes('wechat-fixture') && projectsReply.includes(projectId));
  const selectedReply = await chat('/use wechat-fixture');
  assert.ok(selectedReply.includes('wechat-fixture'));
  assert.equal(store.state.session.workspace.id, projectId);
  assert.ok(transport.some(row => row.tool === 'workspace_context' && row.workspace === projectId));

  // 凭据和客户端保持不变；新增、移除与同名重加均通过正常 CLI 发布到同一个 Hub。
  await mkdir(futureProject);
  await writeFile(join(futureProject, 'marker.txt'), 'future-wechat-project\n');
  await cli(['add', futureProject, '--name', 'wechat-added']);
  const expanded = await original.callTool('list_workspaces', {});
  assert.deepEqual(expanded.workspaces.map(item => item.name).sort(), ['wechat-added', 'wechat-fixture']);
  const futureId = expanded.workspaces.find(item => item.name === 'wechat-added').id;
  assert.ok(typeof futureId === 'string' && futureId.length > 0 && futureId !== projectId);
  const expandedReply = await chat('/projects');
  assert.ok(expandedReply.includes('wechat-added') && expandedReply.includes(futureId),
    'The existing token and bridge must discover a project added after login');
  assert.ok((await chat('/use wechat-added')).includes('wechat-added'));
  assert.equal(store.state.session.workspace.id, futureId);
  assert.ok((await chat('/use ' + futureId)).includes('wechat-added'));
  assert.equal(store.state.session.workspace.id, futureId);
  assert.ok(transport.some(row => row.tool === 'workspace_context' && row.workspace === futureId));

  await cli(['rm', 'wechat-added', '-y']);
  const removedReply = await chat('/projects');
  assert.ok(removedReply.includes(projectId) && !removedReply.includes('wechat-added') && !removedReply.includes(futureId),
    'Removed projects must disappear without restarting or rotating credentials');
  assert.equal(await readFile(join(futureProject, 'marker.txt'), 'utf8'), 'future-wechat-project\n');
  await chat('/use wechat-fixture');
  const contextCallsBeforeMissing = transport.filter(row => row.tool === 'workspace_context').length;
  for (const selector of ['wechat-added', futureId]) {
    assert.ok((await chat('/use ' + selector)).includes('PROJECT_NOT_FOUND'));
    assert.equal(store.state.session.workspace.id, projectId,
      'A failed selection must not replace the current valid project');
  }
  assert.equal(transport.filter(row => row.tool === 'workspace_context').length, contextCallsBeforeMissing,
    'Missing names and IDs must not be routed to another workspace');

  await cli(['add', futureProject, '--name', 'wechat-added']);
  const readded = await original.callTool('list_workspaces', {});
  assert.deepEqual(readded.workspaces.map(item => item.name).sort(), ['wechat-added', 'wechat-fixture']);
  const readdedId = readded.workspaces.find(item => item.name === 'wechat-added').id;
  assert.ok(typeof readdedId === 'string' && readdedId.length > 0 && readdedId !== futureId,
    'A replacement registration must have a new stable ID');
  const readdedReply = await chat('/projects');
  assert.ok(readdedReply.includes(readdedId) && !readdedReply.includes(futureId));
  const contextCallsBeforeStale = transport.filter(row => row.tool === 'workspace_context').length;
  assert.ok((await chat('/use ' + futureId)).includes('PROJECT_NOT_FOUND'));
  assert.equal(store.state.session.workspace.id, projectId);
  assert.equal(transport.filter(row => row.tool === 'workspace_context').length, contextCallsBeforeStale,
    'A stale ID must not select a new registration that reused the old name');
  assert.ok((await chat('/use wechat-added')).includes('wechat-added'));
  assert.equal(store.state.session.workspace.id, readdedId);
  assert.ok((await chat('/use ' + readdedId)).includes('wechat-added'));
  assert.equal(store.state.session.workspace.id, readdedId);
  assert.equal(transport.filter(row => row.method === 'initialize').length, 1,
    'Project changes must work through the original initialized MCP client');
  assert.ok(bridge.commands.client === original, 'Project changes must keep the existing MCP client');
  await chat('/use wechat-fixture');

  const deniedReply = await chat('/run this readonly request must never start an Agent');
  assert.ok(deniedReply.includes('MCP_TOOL_UNAVAILABLE'),
    'allowRun cannot override the tools permitted by the real GLD grant');
  assert.equal(store.state.jobs.length, 0);
  assert.equal(transport.filter(row => row.tool === 'agent_manage').length, 0);

  // 绕开客户端发现缓存硬发请求，验证拒绝来自 GLD 服务端，而非仅桥接的按钮开关。
  const forced = await fetch(endpoint, {
    method: 'POST', redirect: 'error', signal: AbortSignal.timeout(5000),
    headers: {
      Authorization: 'Bearer ' + issued.secret, 'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream', 'MCP-Protocol-Version': '2025-06-18',
    },
    body: JSON.stringify({
      jsonrpc: '2.0', id: 101, method: 'tools/call',
      params: { name: 'agent_manage', arguments: {
        workspace: projectId, action: 'start', agent: 'wechat-test-agent-never-installed',
        prompt: 'must be rejected before execution',
      } },
    }),
  });
  assert.equal(forced.status, 200);
  const refusal = await forced.json();
  assert.equal(refusal.error?.data?.reason, 'unknown_tool', 'GLD must reject unavailable tools itself');

  const rotated = await json(['grant', 'rotate', 'wechat-test-reader', '--ttl', '1h']);
  assert.equal(rotated.grant.id, issued.grant.id, 'Rotation must preserve the grant identity');
  assert.deepEqual(rotated.grant.scope, issued.grant.scope, 'Rotation must preserve AllProjects scope');
  assert.ok(typeof rotated.secret === 'string' && rotated.secret !== issued.secret,
    'Rotation must issue a new secret');
  await assert.rejects(original.callTool('list_workspaces', {}), { code: 'MCP_UNAUTHORIZED' });
  assert.equal(transport.at(-1).status, 401);
  await store.close();
  await runUntilPolled(rotated.secret);
  store = await StateStore.open(bridgeHome);
  bridge.store = store;
  assert.deepEqual(store.state.gld, initialGld, 'Rotated credentials must retain the original binding');
  assert.equal(store.state.session.workspace.id, projectId, 'Rotation must retain the selected project');
  const replacement = new McpClient({ url: endpoint, token: rotated.secret, fetchImpl: liveFetch });
  await replacement.initialize();
  bridge.commands = new ChatCommands(replacement, { allowRun: true, agent: 'wechat-test-agent-never-installed' });
  const afterRotation = await chat('/projects');
  assert.ok(afterRotation.includes(projectId) && afterRotation.includes(readdedId) && !afterRotation.includes(futureId),
    'The rotated token must retain the current dynamic project set');

  await cli(['grant', 'rm', 'wechat-test-reader']);
  await assert.rejects(replacement.callTool('list_workspaces', {}), { code: 'MCP_UNAUTHORIZED' });
  assert.equal(transport.at(-1).status, 401);
  const afterRevocation = await chat('/projects');
  assert.ok(afterRevocation.includes('MCP_UNAUTHORIZED'), 'WeChat must report revoked GLD credentials');
  assert.equal(store.state.jobs.length, 0);

  await store.save({ ...store.state, jobs: [{ workspaceId: projectId, taskId: 'old-reference', state: 'succeeded' }] });
  await store.close();
  const recreated = await json(['grant', 'add', 'wechat-test-reader', '--ttl', '1h']);
  assert.equal(recreated.grant.name, issued.grant.name);
  assert.notEqual(recreated.grant.id, issued.grant.id, 'The same name must not reuse a revoked grant ID');
  const stateFile = join(bridgeHome, 'state.json');
  const before = await readFile(stateFile, 'utf8');
  const pollsBeforeMismatch = startupPolls;
  await assert.rejects(bridgeCli('run', recreated.secret), { code: 'GLD_IDENTITY_CHANGED' });
  assert.equal(startupPolls, pollsBeforeMismatch);
  assert.equal(await readFile(stateFile, 'utf8'), before);

  await bridgeCli('rebind-gld', recreated.secret);
  const rebound = await readState(bridgeHome);
  assert.equal(rebound.gld.grantId, recreated.grant.id);
  assert.deepEqual(rebound.session, {});
  assert.deepEqual(rebound.jobs, []);
  startupMessage = {
    message_id: String(messageId + 1), message_type: 1, message_state: 2,
    from_user_id: 'fixture-owner@im.wechat', context_token: 'synthetic-context',
    item_list: [{ type: 1, text_item: { text: '/projects' } }],
  };
  await runUntilPolled(recreated.secret);
  assert.equal(startupReplies.length, 1, 'The rebound bridge must answer /projects');
  assert.ok(startupReplies[0].includes(projectId) && startupReplies[0].includes(readdedId));
  assert.equal(await readFile(join(project, 'marker.txt'), 'utf8'), 'isolated-wechat-project\n');
  const allReplies = outbound.join('\n');
  assert.ok(!allReplies.includes(issued.secret) && !allReplies.includes(rotated.secret),
    'WeChat replies must not expose GLD credentials');
  assert.ok(!startupReplies[0].includes(recreated.secret), 'The rebound reply must not expose the new credential');
});
