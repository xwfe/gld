import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { StateStore } from '../src/store.mjs';
import { ILinkClient } from '../src/ilink.mjs';
import { McpClient } from '../src/mcp.mjs';
import { ChatCommands } from '../src/commands.mjs';
import { WechatBridge } from '../src/bridge.mjs';

test('HTTP round trip: owner selects project, delegates once, receives review state, and revoked access fails', async (t) => {
  const home = await mkdtemp(join(tmpdir(), 'gld-wechat-roundtrip-'));
  const token = `gld_token_v1.${'1'.repeat(32)}.${Buffer.alloc(32, 2).toString('base64url')}`;
  const replies = [];
  const starts = [];
  const cursors = [];
  let revoked = false;
  let agentState = 'running';
  let clock = 10_000;
  const batches = [{ ret: 0, get_updates_buf: 'cursor-a', msgs: [
    { message_id: '1', message_type: 1, message_state: 2, from_user_id: 'owner',
      context_token: 'context-a', item_list: [{ type: 1, text_item: { text: '/use demo' } }] },
    { message_id: '2', message_type: 1, message_state: 2, from_user_id: 'owner',
      context_token: 'context-b', item_list: [{ type: 1, text_item: { text: '/run verify the example' } }] },
  ] }];
  const server = createServer(async (request, response) => {
    const buffers = [];
    for await (const chunk of request) buffers.push(chunk);
    const body = JSON.parse(Buffer.concat(buffers).toString('utf8'));
    const json = (value, status = 200) => {
      response.writeHead(status, { 'content-type': 'application/json' });
      response.end(JSON.stringify(value));
    };
    if (request.url === '/mcp') {
      assert.equal(request.headers.authorization, `Bearer ${token}`);
      if (revoked) return json({ error: 'synthetic secret must never be echoed' }, 401);
      if (body.method === 'notifications/initialized') { response.writeHead(202); response.end(); return; }
      let result;
      if (body.method === 'initialize') result = { protocolVersion: '2025-06-18' };
      else if (body.method === 'tools/list') {
        result = { tools: ['list_workspaces', 'workspace_context', 'agent_manage'].map(name => ({ name })) };
      } else {
        const { name, arguments: args } = body.params;
        let data;
        if (name === 'list_workspaces') data = { ok: true, workspaces: [{ id: 'project', name: 'demo', kind: 'local' }] };
        else if (name === 'workspace_context') data = { ok: true, instructions: 'synthetic project rules' };
        else if (name === 'agent_manage') {
          assert.equal(args.workspace, 'project');
          if (args.action === 'agents') data = { ok: true, delegation: 'auto', agents: [{ name: 'codex', installed: true }] };
          else {
            if (args.action === 'start') starts.push(args);
            data = { ok: true, task_id: 'task-one', state: agentState,
              recap: agentState === 'awaiting_review' ? 'Example verification finished.' : '' };
          }
        }
        result = { content: [], structuredContent: data, isError: false };
      }
      return json({ jsonrpc: '2.0', id: body.id, result });
    }
    assert.equal(request.headers.authorization, 'Bearer synthetic-bot-token');
    if (request.url === '/ilink/bot/getupdates') {
      cursors.push(body.get_updates_buf);
      return json(batches.shift() ?? { ret: 0, get_updates_buf: 'cursor-a', msgs: [] });
    }
    assert.equal(request.url, '/ilink/bot/sendmessage');
    replies.push(body.msg);
    return json({ ret: 0 });
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const origin = `http://127.0.0.1:${server.address().port}`;
  const store = await StateStore.open(home);
  t.after(async () => {
    await store.close();
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
    await rm(home, { recursive: true, force: true });
  });
  await store.save({ ...store.state, binding: { botId: 'bot', ownerId: 'owner',
    botToken: 'synthetic-bot-token', baseUrl: 'https://ilinkai.weixin.qq.com' } });
  const mcp = new McpClient({ url: `${origin}/mcp`, token });
  await mcp.initialize();
  const ilink = new ILinkClient({ token: 'synthetic-bot-token', fetchImpl: (url, options) =>
    fetch(`${origin}${new URL(url).pathname}`, options) });
  const bridge = new WechatBridge({ store, ilink, commands: new ChatCommands(mcp, { allowRun: true }), now: () => clock });
  const batch = await ilink.getUpdates(store.state.cursor);
  await bridge.receive(batch);
  await bridge.drain();
  assert.equal(starts.length, 1);
  assert.equal(starts[0].client_request_id, store.state.inbox[1].key);
  assert.deepEqual(replies.map(reply => reply.context_token), ['context-a', 'context-b']);
  assert.ok(replies.every(reply => reply.to_user_id === 'owner'));
  await bridge.receive(batch);
  await bridge.drain();
  assert.equal(starts.length, 1);
  assert.equal(replies.length, 2);
  agentState = 'awaiting_review';
  clock += 20_000;
  await bridge.pollJobs();
  await bridge.drain();
  assert.match(replies[2].item_list[0].text_item.text, /等待审核/);
  assert.equal(replies[2].context_token, 'context-b');
  revoked = true;
  await bridge.receive({ msgs: [{ ...batch.msgs[1], message_id: '3',
    item_list: [{ type: 1, text_item: { text: '/status' } }] }] });
  await bridge.drain();
  assert.match(replies[3].item_list[0].text_item.text, /MCP_UNAUTHORIZED/);
  assert.doesNotMatch(JSON.stringify(replies), /synthetic secret/);
  await ilink.getUpdates(store.state.cursor);
  assert.deepEqual(cursors, ['', 'cursor-a']);
});
