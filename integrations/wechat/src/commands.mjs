import { McpError } from './mcp.mjs';

const HELP = [
  'GLD 微信桥接',
  '/projects 实时查看可访问项目',
  '/use <完整项目名或 ID> 设置后续消息的默认项目',
  '/agents 查看本项目 Agent',
  '/tasks 查看本项目自己的任务',
  '/status [任务 ID] 查看任务结果',
  '/run <任务描述> 派发给配置的 Agent',
  '/stop <任务 ID> 停止指定任务',
  '切换默认项目不改变授权范围，也不停止其他项目已派发的任务。',
  '派发和停止需本机开启 allowRun，且 GLD 授权与项目配置允许。',
].join('\n');

const STATES = {
  waiting_local_approval: '等待本机批准',
  dispatching: '派发中',
  running: '执行中',
  awaiting_review: 'Agent 已交回结果，等待审核',
  accepted: '任务已审核接受',
  rejected: '任务审核未接受',
  failed: '执行失败',
  timeout: '执行超时',
  stopped: '已停止',
  interrupted: '执行已中断',
  unknown: '执行状态未知，请核对后再操作',
  denied: '本机已拒绝',
  expired: '批准请求已过期',
};

function snippet(value, limit = 1200) {
  return typeof value === 'string'
    ? [...value.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, '')].slice(0, limit).join('')
    : '';
}

function workspace(session) {
  if (!session.workspace?.id) throw new McpError('NO_WORKSPACE', '请先用 /projects 和 /use 选择项目。');
  return session.workspace;
}

function taskIdentifier(value) {
  if (!value || /\s/.test(value) || value.length > 128) {
    throw new McpError('TASK_ID_REQUIRED', '请提供一个明确的任务 ID。');
  }
  return value;
}

function jobResult(workspaceId, result) {
  if (typeof result.task_id !== 'string' || !result.task_id || typeof result.state !== 'string') {
    throw new McpError('INVALID_TASK_RESPONSE', 'GLD 未返回可查询的任务记录，请先用 /tasks 核对。', { outcomeUnknown: true });
  }
  const job = { workspaceId, taskId: result.task_id, state: result.state };
  const lines = [`任务：${snippet(job.taskId, 128)}`, `状态：${STATES[job.state] ?? '未知状态，请在本机核对'}`];
  const recap = snippet(result.recap);
  if (recap) lines.push(recap);
  if (job.state === 'waiting_local_approval') lines.push('请在本机使用 gld agent approve 批准此任务；微信桥接不会代为批准。');
  if (job.state === 'awaiting_review') lines.push('请核对改动并运行相关测试，再决定是否接受。');
  return { text: lines.join('\n'), job };
}

export class ChatCommands {
  constructor(client, { agent = 'codex', allowRun = false } = {}) {
    this.client = client;
    this.agent = agent;
    this.allowRun = allowRun;
  }

  async handle(text, currentSession = {}, { messageKey, signal } = {}) {
    const session = structuredClone(currentSession);
    const input = typeof text === 'string' ? text.trim() : '';
    if (!input) return { text: HELP, session };
    const parsed = /^\/([^\s]+)(?:\s+([\s\S]*))?$/.exec(input);
    const action = parsed ? parsed[1].toLowerCase() : (this.allowRun ? 'run' : 'help');
    const argument = parsed ? (parsed[2] ?? '').trim() : input;
    const call = (name, args) => this.client.callTool(name, args, { signal });

    if (action === 'help') return { text: HELP, session };
    if (action === 'projects') {
      const listed = await call('list_workspaces', {});
      const projects = this.#projects(listed);
      return {
        text: projects.length
          ? projects.map(item => `${snippet(item.name || item.id, 120)} [${snippet(item.kind, 16)}]\n${snippet(item.id, 128)}`).join('\n\n')
          : '当前授权下没有可访问项目。',
        session,
      };
    }
    if (action === 'use') {
      if (!argument) throw new McpError('PROJECT_REQUIRED', '请提供完整项目名或 ID。');
      const projects = this.#projects(await call('list_workspaces', {}));
      const exactId = projects.find(item => item.id === argument);
      const matches = exactId ? [exactId] : projects.filter(item => item.name === argument);
      if (matches.length !== 1) {
        throw new McpError('PROJECT_NOT_FOUND', '没有唯一匹配的可访问项目，请用 /projects 中的完整名称或 ID。');
      }
      const chosen = matches[0];
      await call('workspace_context', { workspace: chosen.id });
      session.workspace = { id: chosen.id, name: chosen.name || chosen.id, kind: chosen.kind };
      delete session.taskId;
      return { text: `已选择项目：${snippet(chosen.name || chosen.id, 120)}`, session };
    }
    if (!['agents', 'tasks', 'status', 'run', 'stop'].includes(action)) return { text: HELP, session };

    const selected = workspace(session);
    const manage = args => call('agent_manage', { workspace: selected.id, ...args });
    if (action === 'agents') {
      const listed = await manage({ action: 'agents' });
      const rows = (listed.agents ?? []).map(agent => `${snippet(agent.name, 80)}：${agent.installed ? '已安装' : '未安装'}`);
      return { text: [`项目委派：${snippet(listed.delegation, 16)}`, ...(rows.length ? rows : ['没有可用 Agent。'])].join('\n'), session };
    }
    if (action === 'tasks') {
      const listed = await manage({ action: 'list' });
      const rows = (listed.tasks ?? []).slice(0, 20).map(task => `${snippet(task.task_id, 128)}\n${STATES[task.state] ?? '未知状态'}`);
      return { text: rows.join('\n\n') || '当前项目没有此授权创建的任务。', session };
    }
    if (action === 'status') {
      const id = taskIdentifier(argument || session.taskId);
      const rendered = jobResult(selected.id, await manage({ action: 'status', task_id: id }));
      session.taskId = rendered.job.taskId;
      return { ...rendered, session };
    }
    if (!this.allowRun) throw new McpError('RUN_DISABLED', '桥接未开启任务执行，请先在本机配置 allowRun。');
    if (action === 'stop') {
      const id = taskIdentifier(argument);
      const rendered = jobResult(selected.id, await manage({ action: 'stop', task_id: id }));
      session.taskId = rendered.job.taskId;
      return { ...rendered, session };
    }
    if (!argument) throw new McpError('PROMPT_REQUIRED', '请在 /run 后写明任务描述。');
    if (!messageKey || typeof messageKey !== 'string' || messageKey.length > 128) {
      throw new McpError('MESSAGE_KEY_REQUIRED', '本条消息缺少稳定标识，无法安全派发任务。');
    }
    const current = this.#projects(await call('list_workspaces', {})).find(item => item.id === selected.id);
    if (!current) throw new McpError('PROJECT_NOT_FOUND', '当前授权已无法访问所选项目，请重新选择。');
    if (current.kind !== 'local') {
      throw new McpError('REMOTE_AGENT_UNSUPPORTED', '当前桥接仅支持派发到 GLD 的本机项目，原生节点和 CCNM 项目尚未开放此入口。');
    }
    const profiles = await manage({ action: 'agents' });
    if (!['ask', 'auto'].includes(profiles.delegation)) {
      throw new McpError('AGENT_DELEGATION_OFF', '当前项目未启用 Agent 委派，请在本机配置后重试。');
    }
    const agent = (profiles.agents ?? []).find(item => item.name === this.agent);
    if (!agent) throw new McpError('AGENT_NOT_AVAILABLE', '配置的 Agent 不在本项目名单中。');
    const result = await manage({
      action: 'start',
      agent: this.agent,
      prompt: argument,
      client_request_id: messageKey,
    });
    const rendered = jobResult(selected.id, result);
    session.taskId = rendered.job.taskId;
    return { ...rendered, session };
  }

  async pollJob(job, { signal } = {}) {
    const result = await this.client.callTool('agent_manage', {
      workspace: job.workspaceId, action: 'status', task_id: job.taskId,
    }, { signal });
    return jobResult(job.workspaceId, result);
  }

  #projects(result) {
    if (!Array.isArray(result.workspaces)) throw new McpError('INVALID_PROJECTS_RESPONSE', 'GLD 项目列表格式不正确。');
    return result.workspaces;
  }
}
