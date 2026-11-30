import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { McpClient, McpError } from '../src/mcp.mjs';

const token = `gld_token_v1.${'a'.repeat(32)}.${Buffer.alloc(32, 7).toString('base64url')}`;
const tools = ['list_workspaces', 'workspace_context', 'agent_manage'];

async function serverFixture(t, handler) {
  const requests = [];
  const server = createServer(async (request, response) => {
    let raw = '';
    for await (const chunk of request) raw += chunk;
    const body = JSON.parse(raw);
    requests.push({ body, headers: request.headers });
    const json = result => {
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ jsonrpc: '2.0', id: body.id, result }));
    };
    if (body.method === 'initialize') return json({ protocolVersion: '2025-06-18' });
    if (body.method === 'notifications/initialized') {
      response.writeHead(202);
      return response.end();
    }
    if (body.method === 'tools/list') return json({ tools: tools.map(name => ({ name })) });
    handler({ body, response, json, request });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(async () => {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  });
  const url = `http://127.0.0.1:${server.address().port}/mcp`;
  const client = new McpClient({ url, token });
  await client.initialize();
  return { client, requests, url };
}

test('real HTTP initializes, authenticates every request and reads structured results', async t => {
  const { client, requests } = await serverFixture(t, ({ json }) => json({
    structuredContent: { ok: true, workspaces: [] }, isError: false,
  }));
  assert.deepEqual([...client.tools], tools);
  assert.deepEqual(await client.callTool('list_workspaces', {}), { ok: true, workspaces: [] });
  assert.deepEqual(requests.map(item => item.body.method),
    ['initialize', 'notifications/initialized', 'tools/list', 'tools/call']);
  assert.equal(requests[1].body.id, undefined);
  for (const item of requests) {
    assert.equal(item.headers.authorization, `Bearer ${token}`);
    assert.equal(item.headers['mcp-protocol-version'], '2025-06-18');
  }
  assert.deepEqual(requests[3].body.params, { name: 'list_workspaces', arguments: {} });
});

test('text JSON remains a supported MCP result representation', async t => {
  const { client } = await serverFixture(t, ({ json }) => json({
    content: [{ type: 'text', text: JSON.stringify({ ok: true, tasks: [] }) }],
  }));
  assert.deepEqual(await client.callTool('agent_manage', { workspace: 'p1', action: 'list' }), { ok: true, tasks: [] });
});

test('only configured HTTPS or loopback /mcp endpoints and canonical API tokens are accepted', () => {
  for (const url of [
    'http://example.com/mcp', 'https://example.com/other', 'https://user:pass@example.com/mcp',
    'https://example.com/mcp?token=secret', 'https://example.com/mcp#secret',
    'file:///mcp', 'http://127.0.0.1.evil.test/mcp',
  ]) assert.throws(() => new McpClient({ url, token }), { code: 'INVALID_MCP_URL' });
  for (const url of ['https://example.com/mcp', 'http://localhost:8080/mcp', 'http://[::1]:8080/mcp']) {
    assert.doesNotThrow(() => new McpClient({ url, token }));
  }
  for (const invalid of ['', 'oauth-access', ' ' + token, token.slice(0, -1) + 'B']) {
    assert.throws(() => new McpClient({ url: 'https://example.com/mcp', token: invalid }), { code: 'INVALID_MCP_TOKEN' });
  }
});

test('revocation 401 and tool permission failures are errors, without echoing remote secrets', async t => {
  let mode = 'revoked';
  const { client, url } = await serverFixture(t, ({ response, json }) => {
    if (mode === 'revoked') {
      response.writeHead(401);
      return response.end(token);
    }
    json({ isError: true, structuredContent: {
      ok: false, error: { code: 'AGENT_DELEGATION_NOT_ALLOWED', message: token },
    } });
  });
  for (const code of ['MCP_UNAUTHORIZED', 'AGENT_DELEGATION_NOT_ALLOWED']) {
    await assert.rejects(client.callTool('agent_manage', { action: 'start' }), error => {
      assert.equal(error.code, code);
      assert.equal(error.outcomeUnknown, false);
      assert.ok(!error.message.includes(token));
      assert.ok(!error.message.includes(url));
      return true;
    });
    mode = 'permission';
  }
});

test('ok:false is rejected even without isError', async t => {
  const { client } = await serverFixture(t, ({ json }) => json({
    structuredContent: { ok: false, error: { code: 'PROJECT_ACCESS_DENIED' } },
  }));
  await assert.rejects(client.callTool('list_workspaces', {}), { code: 'PROJECT_ACCESS_DENIED' });
});

test('JSON-RPC errors and explicit outcome-unknown tool errors remain failures', async t => {
  let rpc = true;
  const { client } = await serverFixture(t, ({ body, response, json }) => {
    if (rpc) return response.end(JSON.stringify({
      jsonrpc: '2.0', id: body.id, error: { code: -32603, message: token },
    }));
    json({ isError: true, structuredContent: {
      ok: false, error: { code: 'REMOTE_OUTCOME_UNKNOWN', message: token },
    } });
  });
  await assert.rejects(client.callTool('list_workspaces', {}), { code: 'MCP_RPC_ERROR' });
  rpc = false;
  await assert.rejects(client.callTool('agent_manage', { action: 'start' }), {
    code: 'REMOTE_OUTCOME_UNKNOWN', outcomeUnknown: true,
  });
});

test('lost start and stop responses are unknown and are never automatically retried', async t => {
  const { client, requests } = await serverFixture(t, ({ request }) => request.socket.destroy());
  for (const action of ['start', 'stop']) {
    const before = requests.length;
    await assert.rejects(client.callTool('agent_manage', { workspace: 'p1', action }), {
      code: 'MCP_TRANSPORT_ERROR', outcomeUnknown: true,
    });
    assert.equal(requests.length, before + 1);
  }
  await assert.rejects(client.callTool('agent_manage', { action: 'status' }), {
    code: 'MCP_TRANSPORT_ERROR', outcomeUnknown: false,
  });
});

test('GLD generation failure shape distinguishes lost replies from an unexecuted request', async t => {
  let reason = 'generation_lost';
  const { client, requests } = await serverFixture(t, ({ body, response }) => {
    response.end(JSON.stringify({
      jsonrpc: '2.0', id: body.id,
      error: { code: -32603, message: 'Exec RPC worker failed', data: {
        stage: 'generation', reason, retryable: reason === 'generation_unavailable',
      } },
    }));
  });
  for (const next of ['generation_lost', 'worker_failed', 'generation_unavailable']) {
    reason = next;
    const before = requests.length;
    await assert.rejects(client.callTool('agent_manage', { action: 'start' }), {
      code: next === 'generation_unavailable' ? 'MCP_RPC_ERROR' : 'MCP_OUTCOME_UNKNOWN',
      outcomeUnknown: next !== 'generation_unavailable',
    });
    assert.equal(requests.length, before + 1);
  }
});

test('pre-cancelled request never dispatches and unadvertised tools are rejected locally', async t => {
  const { client, requests } = await serverFixture(t, ({ json }) => json({ structuredContent: { ok: true } }));
  const before = requests.length;
  await assert.rejects(client.callTool('agent_manage', { action: 'start' }, { signal: AbortSignal.abort() }), {
    code: 'MCP_CANCELLED', outcomeUnknown: false,
  });
  await assert.rejects(client.callTool('exec_command', {}), { code: 'MCP_TOOL_UNAVAILABLE' });
  assert.equal(requests.length, before);
});

test('transport disables redirects and an abort after dispatch is unknown for writes', async () => {
  let count = 0;
  const client = new McpClient({
    url: 'https://example.com/mcp', token,
    fetchImpl: async (_url, options) => {
      assert.equal(options.redirect, 'error');
      assert.ok(options.signal instanceof AbortSignal);
      const body = JSON.parse(options.body);
      count++;
      if (body.method === 'notifications/initialized') return new Response(null, { status: 202 });
      const result = body.method === 'initialize' ? { protocolVersion: '2025-06-18' }
        : body.method === 'tools/list' ? { tools: tools.map(name => ({ name })) } : undefined;
      if (result) return Response.json({ jsonrpc: '2.0', id: body.id, result });
      throw new DOMException('private URL or token', 'TimeoutError');
    },
  });
  await client.initialize();
  await assert.rejects(client.callTool('agent_manage', { action: 'start' }), error => {
    assert.ok(error instanceof McpError);
    assert.equal(error.outcomeUnknown, true);
    assert.ok(!error.message.includes('private'));
    return true;
  });
  assert.equal(count, 4);
});
