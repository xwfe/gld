const PROTOCOL_VERSION = '2025-06-18';
const REQUEST_TIMEOUT_MS = 30_000;

export class McpError extends Error {
  constructor(code, message, { outcomeUnknown = false } = {}) {
    super(message);
    this.name = 'McpError';
    this.code = code;
    this.outcomeUnknown = outcomeUnknown;
  }
}

function endpoint(value) {
  let url;
  try { url = new URL(value); } catch {
    throw new McpError('INVALID_MCP_URL', '请配置有效的 GLD MCP 地址。');
  }
  const loopback = ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
  if ((url.protocol !== 'https:' && !(url.protocol === 'http:' && loopback))
      || url.username || url.password || url.search || url.hash || url.pathname !== '/mcp') {
    throw new McpError('INVALID_MCP_URL', 'GLD 地址须为 HTTPS /mcp；仅本机回环地址允许 HTTP，且不能含凭据或查询参数。');
  }
  return url.href;
}

function credential(value) {
  const match = typeof value === 'string'
    && /^gld_token_v1\.[0-9a-f]{32}\.([A-Za-z0-9_-]{43})$/.exec(value);
  if (!match || Buffer.from(match[1], 'base64url').length !== 32
      || Buffer.from(match[1], 'base64url').toString('base64url') !== match[1]) {
    throw new McpError('INVALID_MCP_TOKEN', '请配置独立签发的 GLD API token；桥接不读取或提取 OAuth 凭据。');
  }
  return value;
}

function changesState(name, args) {
  return name === 'agent_manage' && ['start', 'stop'].includes(args?.action);
}

function toolFailure(value, fallback = 'GLD_TOOL_ERROR') {
  const rawCode = value?.error?.code ?? value?.error_code;
  const code = typeof rawCode === 'string' && /^[A-Z][A-Z0-9_]{0,63}$/.test(rawCode)
    ? rawCode : fallback;
  const messages = {
    AGENT_DELEGATION_OFF: '当前项目未启用 Agent 委派，请在本机配置后重试。',
    AGENT_DELEGATION_NOT_ALLOWED: '当前 GLD 授权不允许 Agent 委派。',
    AGENT_NOT_ALLOWED: '当前项目未允许所选 Agent。',
    AGENT_TASK_NOT_FOUND: '当前项目或授权范围内找不到这个任务。',
    AUTH_NOT_READY: 'GLD 授权尚未就绪；请先完成对应版本的授权接入。',
    PROJECT_ACCESS_DENIED: '当前 GLD 授权已无法访问这个项目。',
  };
  const unknown = code.includes('OUTCOME_UNKNOWN');
  return new McpError(code, unknown
    ? '请求结果未知，可能已执行。请先查询任务，不要重复派发。'
    : (messages[code] ?? 'GLD 拒绝了这次操作，请在本机查看对应错误码。'),
  { outcomeUnknown: unknown });
}

export class McpClient {
  #url;
  #token;
  #fetch;
  #nextId = 1;
  #version = PROTOCOL_VERSION;
  #initialized = false;

  constructor({ url, token, fetchImpl = fetch }) {
    this.#url = endpoint(url);
    this.#token = credential(token);
    this.#fetch = fetchImpl;
    this.tools = new Set();
  }

  async initialize({ signal } = {}) {
    this.#initialized = false;
    this.tools.clear();
    const result = await this.#request('initialize', {
      protocolVersion: PROTOCOL_VERSION,
      capabilities: {},
      clientInfo: { name: 'gld-wechat', version: '0.1.0' },
    }, { signal });
    if (!['2025-03-26', PROTOCOL_VERSION].includes(result?.protocolVersion)) {
      throw new McpError('MCP_PROTOCOL_UNSUPPORTED', 'GLD 返回了桥接尚不支持的 MCP 协议版本。');
    }
    this.#version = result.protocolVersion;
    await this.#request('notifications/initialized', {}, { signal, notification: true });
    const listed = await this.#request('tools/list', {}, { signal });
    if (!Array.isArray(listed?.tools)) {
      throw new McpError('INVALID_MCP_RESPONSE', 'GLD 工具列表格式不正确。');
    }
    this.tools = new Set(listed.tools.filter(tool => typeof tool?.name === 'string').map(tool => tool.name));
    this.#initialized = true;
    return { protocolVersion: this.#version, tools: [...this.tools] };
  }

  async callTool(name, args, { signal } = {}) {
    if (!this.#initialized) {
      throw new McpError('MCP_NOT_INITIALIZED', '请先初始化 GLD 连接。');
    }
    if (!this.tools.has(name)) {
      throw new McpError('MCP_TOOL_UNAVAILABLE', '当前 GLD 连接没有提供所需工具。');
    }
    const mutation = changesState(name, args);
    const result = await this.#request('tools/call', { name, arguments: args }, { signal, mutation });
    let data = result?.structuredContent;
    if (data === undefined) {
      const text = result?.content?.find(item => item.type === 'text')?.text;
      try { data = JSON.parse(text); } catch {
        throw new McpError('INVALID_MCP_RESPONSE', 'GLD 工具结果格式不正确。', { outcomeUnknown: mutation });
      }
    }
    if (!data || typeof data !== 'object' || Array.isArray(data)) {
      throw new McpError('INVALID_MCP_RESPONSE', 'GLD 工具结果格式不正确。', { outcomeUnknown: mutation });
    }
    if (result.isError === true || data.ok === false) throw toolFailure(data);
    return data;
  }

  async #request(method, params, { signal, mutation = false, notification = false } = {}) {
    if (signal?.aborted) throw new McpError('MCP_CANCELLED', 'GLD 请求已取消。');
    const id = notification ? undefined : this.#nextId++;
    const body = { jsonrpc: '2.0', ...(notification ? {} : { id }), method, params };
    let response;
    try {
      response = await this.#fetch(this.#url, {
        method: 'POST',
        redirect: 'error',
        headers: {
          Authorization: `Bearer ${this.#token}`,
          'Content-Type': 'application/json',
          Accept: 'application/json, text/event-stream',
          'MCP-Protocol-Version': this.#version,
        },
        body: JSON.stringify(body),
        signal: AbortSignal.any([AbortSignal.timeout(REQUEST_TIMEOUT_MS), ...(signal ? [signal] : [])]),
      });
    } catch {
      throw new McpError('MCP_TRANSPORT_ERROR', mutation
        ? 'GLD 请求结果未知，可能已执行。请先查询任务，不要重复派发。'
        : 'GLD 连接中断或请求超时，请检查服务连接。',
      { outcomeUnknown: mutation });
    }
    if (!response.ok) {
      const code = response.status === 401 ? 'MCP_UNAUTHORIZED'
        : response.status === 403 ? 'MCP_FORBIDDEN' : 'MCP_HTTP_ERROR';
      const message = response.status === 401 ? 'GLD 凭据已失效或未被接受，请在本机更新授权。'
        : response.status === 403 ? '当前 GLD 授权不允许此操作。'
          : 'GLD 服务未能处理这次请求。';
      throw new McpError(code, message, { outcomeUnknown: mutation && response.status >= 500 });
    }
    if (notification) return undefined;
    let reply;
    try { reply = await response.json(); } catch {
      throw new McpError('INVALID_MCP_RESPONSE', 'GLD 返回了无法解析的响应。', { outcomeUnknown: mutation });
    }
    if (reply?.jsonrpc !== '2.0' || reply.id !== id) {
      throw new McpError('INVALID_MCP_RESPONSE', 'GLD 返回了不匹配的响应。', { outcomeUnknown: mutation });
    }
    if (reply.error) {
      const details = reply.error.data;
      if (mutation && reply.error.code === -32603 && details?.retryable !== true
          && details?.reason !== 'generation_unavailable') {
        throw new McpError('MCP_OUTCOME_UNKNOWN', 'GLD 执行过程失败，结果未知。请先查询任务，不要重复派发。', { outcomeUnknown: true });
      }
      throw toolFailure(details && typeof details === 'object'
        ? { ...details, error: details.error ?? { code: details.code } }
        : {}, 'MCP_RPC_ERROR');
    }
    if (!Object.hasOwn(reply, 'result')) {
      throw new McpError('INVALID_MCP_RESPONSE', 'GLD 响应缺少结果。', { outcomeUnknown: mutation });
    }
    return reply.result;
  }
}
