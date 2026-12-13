#!/usr/bin/env node
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { createInterface } from 'node:readline/promises';
import { setTimeout as delay } from 'node:timers/promises';
import { ILinkClient, ILinkError, OFFICIAL_ORIGIN, validateApiOrigin } from './ilink.mjs';
import { McpClient, McpError } from './mcp.mjs';
import { ChatCommands } from './commands.mjs';
import { StateStore, StoreError, readState, unlockStore } from './store.mjs';
import { ACTIVE_JOBS, WechatBridge } from './bridge.mjs';

const HELP = `GLD 微信 iLink 桥接

node integrations/wechat/src/cli.mjs login [--home <目录>]
node integrations/wechat/src/cli.mjs run [--agent codex] [--allow-run]
node integrations/wechat/src/cli.mjs rebind-gld [--discard-jobs]
node integrations/wechat/src/cli.mjs status
node integrations/wechat/src/cli.mjs unlock

run 和 rebind-gld 从 GLD_MCP_URL 和 GLD_MCP_TOKEN 读取专用 API token 接入信息。
默认仅查询；--allow-run 允许已绑定微信用户通过 GLD 的现有授权委派或停止 Agent。
rebind-gld 切换 GLD 授权，清空原项目和任务引用；有活动任务时需显式加 --discard-jobs。
数据目录：--home、GLD_WECHAT_HOME，或 ~/.config/gld-wechat。
login 展示官方登录链接；手机微信打开后确认，需要时按提示输入验证码。
unlock 仅清除所属进程已退出的锁。`;

function fail(code, message) { return Object.assign(new Error(message), { code, publicMessage: true }); }

async function currentGrantId(mcp, signal) {
  const { caller } = await mcp.callTool('list_workspaces', {}, { signal });
  if (caller?.kind !== 'mcp' || typeof caller.grant_id !== 'string' || !caller.grant_id.trim()) {
    throw fail('GLD_IDENTITY_UNAVAILABLE', 'GLD 未返回已认证的授权 ID，请核对服务版本和专用 API token。');
  }
  return caller.grant_id;
}

async function rebindGld(store, grantId, discardJobs) {
  if (store.state.gld?.grantId === grantId) {
    console.log('当前 GLD 授权与状态目录一致，无需切换。');
    return;
  }
  const active = store.state.jobs.filter(job => ACTIVE_JOBS.has(job.state));
  if (active.length && !discardJobs) {
    const ids = JSON.stringify(active.map(job => job.taskId));
    throw fail('ACTIVE_JOBS_REMAIN', `仍有活动任务 ${ids}；确认放弃本地任务引用后再加 --discard-jobs。`);
  }
  const inbox = store.state.inbox.map(entry => {
    if (entry.status === 'processing') {
      return { ...entry, status: 'outcome_unknown', error: 'EXECUTION_OUTCOME_UNKNOWN' };
    }
    if (entry.status === 'pending') return { ...entry, status: 'failed', error: 'GLD_IDENTITY_CHANGED' };
    return entry;
  });
  await store.save({ ...store.state, inbox, session: {}, jobs: [], gld: { grantId, boundAt: Date.now() } });
  console.log('已绑定当前 GLD 授权；原项目、任务引用和未执行消息不会交给新授权。');
}

export async function login(store, { output = console.log, ask, signal,
  clientFactory = (options) => new ILinkClient(options), wait = delay, now = Date.now } = {}) {
  let client = clientFactory({ baseUrl: OFFICIAL_ORIGIN });
  let qr = await client.createQr({
    localTokens: store.state.binding && !store.state.reauthRequired ? [store.state.binding.botToken] : [],
  });
  const display = () => output(`请用本人手机微信打开下方官方登录链接并确认。请勿转发此链接：\n${qr.qrcode_img_content}`);
  display();
  let verifyCode;
  let refreshes = 0;
  let redirects = 0;
  const deadline = now() + 10 * 60_000;
  while (!signal?.aborted && now() < deadline) {
    let status;
    try {
      status = await client.qrStatus(qr.qrcode, { verifyCode, signal });
    } catch (error) {
      if (!error.retryable || signal?.aborted) throw error;
      await wait(1_000, undefined, { signal });
      continue;
    }
    switch (status.status) {
      case 'confirmed': {
        const binding = {
          botId: status.ilink_bot_id, ownerId: status.ilink_user_id,
          botToken: status.bot_token, baseUrl: validateApiOrigin(status.baseurl),
        };
        if (![binding.botId, binding.ownerId, binding.botToken].every((value) => typeof value === 'string' && value)) {
          throw fail('INVALID_BINDING', '微信返回的绑定信息不完整，没有保存。');
        }
        const old = store.state.binding;
        if (old && (old.botId !== binding.botId || old.ownerId !== binding.ownerId)) {
          throw fail('ACCOUNT_CHANGED', '该目录属于另一份微信绑定；请换一个 --home 目录登录，原记录已保留。');
        }
        await store.save({ ...store.state, binding, reauthRequired: false });
        output('微信绑定已保存。配置 GLD_MCP_URL / GLD_MCP_TOKEN 后运行 run。');
        return;
      }
      case 'need_verifycode':
      case 'confirmed_but_need_verifycode':
        if (!ask) throw fail('PIN_REQUIRED', '微信要求输入验证码；请在交互终端重新运行 login。');
        verifyCode = (await ask('输入微信手机上显示的验证码：')).trim();
        if (!/^\d+$/.test(verifyCode)) throw fail('INVALID_PIN', '请输入微信手机上显示的数字验证码。');
        break;
      case 'scaned':
        verifyCode = undefined;
        break;
      case 'scaned_but_redirect': {
        if (++redirects > 4 || typeof status.redirect_host !== 'string') {
          throw fail('INVALID_REDIRECT', '微信扫码路由无效，请重新登录。');
        }
        client = clientFactory({ baseUrl: validateApiOrigin(`https://${status.redirect_host}`) });
        break;
      }
      case 'expired':
      case 'verify_code_blocked':
        if (++refreshes > 2) throw fail('QR_EXPIRED', '登录链接已失效，请重新运行 login。');
        verifyCode = undefined;
        redirects = 0;
        client = clientFactory({ baseUrl: OFFICIAL_ORIGIN });
        qr = await client.createQr();
        display();
        break;
      case 'binded_redirect':
        if (store.state.binding && !store.state.reauthRequired) {
          output('微信已绑定该实例，原凭据保持。可运行 run 检查收发。');
          return;
        }
        throw fail('ALREADY_BOUND', '微信提示已绑定，但本目录没有可用凭据；请在微信重新授权后登录。');
      case 'wait':
        break;
      default:
        throw fail('UNKNOWN_QR_STATE', '微信返回未支持的登录状态，没有保存凭据。');
    }
    await wait(500, undefined, { signal });
  }
  throw fail('LOGIN_CANCELLED', '登录已取消或超时，没有变更已有绑定。');
}

export async function main(argv = process.argv.slice(2), env = process.env) {
  const { values, positionals } = parseArgs({ args: argv, allowPositionals: true, options: {
    home: { type: 'string' }, agent: { type: 'string', default: 'codex' },
    'allow-run': { type: 'boolean', default: false }, help: { type: 'boolean', short: 'h' },
    'discard-jobs': { type: 'boolean', default: false },
  } });
  const command = positionals[0] ?? 'help';
  if (values.help || command === 'help') { console.log(HELP); return; }
  if (positionals.length > 1 || !['login', 'run', 'rebind-gld', 'status', 'unlock'].includes(command)) {
    throw fail('INVALID_COMMAND', '命令不正确，运行 --help 查看用法。');
  }
  const directory = resolve(values.home ?? env.GLD_WECHAT_HOME ?? join(homedir(), '.config', 'gld-wechat'));
  if (command === 'status') {
    const state = await readState(directory);
    const receipts = {};
    for (const entry of state.inbox) receipts[entry.status] = (receipts[entry.status] ?? 0) + 1;
    console.log(JSON.stringify({ bound: Boolean(state.binding), reauthRequired: state.reauthRequired,
      gldGrantId: state.gld?.grantId ?? null,
      project: state.session.workspace?.name ?? null, receipts,
      jobs: state.jobs.map(({ taskId, state: jobState }) => ({ taskId, state: jobState })),
    }, null, 2));
    return;
  }
  if (command === 'unlock') {
    console.log(await unlockStore(directory) ? '已清除退出进程遗留的锁。' : '没有遗留锁。');
    return;
  }
  const store = await StateStore.open(directory);
  const abort = new AbortController();
  const stop = () => abort.abort();
  process.once('SIGINT', stop);
  process.once('SIGTERM', stop);
  let readline;
  try {
    if (command === 'login') {
      if (process.stdin.isTTY) readline = createInterface({ input: process.stdin, output: process.stdout });
      await login(store, { signal: abort.signal,
        ask: readline ? (question) => readline.question(question, { signal: abort.signal }) : undefined });
      return;
    }
    if (command === 'run' && (!store.state.binding || store.state.reauthRequired)) {
      throw fail('LOGIN_REQUIRED', '请先运行 login 完成微信绑定或重新授权。');
    }
    const mcp = new McpClient({ url: env.GLD_MCP_URL, token: env.GLD_MCP_TOKEN });
    await mcp.initialize({ signal: abort.signal });
    const grantId = await currentGrantId(mcp, abort.signal);
    if (command === 'rebind-gld') {
      await rebindGld(store, grantId, values['discard-jobs']);
      return;
    }
    if (!store.state.gld) {
      await store.save({ ...store.state, gld: { grantId, boundAt: Date.now() } });
      console.error('[wechat] gld_identity_bound');
    } else if (store.state.gld.grantId !== grantId) {
      throw fail('GLD_IDENTITY_CHANGED', '当前 GLD 授权与状态目录不匹配；请使用新的状态目录或运行 rebind-gld。');
    }
    const ilink = new ILinkClient({ baseUrl: store.state.binding.baseUrl, token: store.state.binding.botToken });
    const bridge = new WechatBridge({ store, ilink,
      commands: new ChatCommands(mcp, { agent: values.agent, allowRun: values['allow-run'] }),
      log: (event, code) => console.error(`[wechat] ${event}${code ? ` (${code})` : ''}`),
    });
    console.log('桥接已启动；仅接收绑定者私聊。在微信发送 /help 开始。');
    await ilink.notify('start', { signal: abort.signal }).catch(() => {});
    try { await bridge.run({ signal: abort.signal }); }
    finally { await ilink.notify('stop', { signal: AbortSignal.timeout(3_000) }).catch(() => {}); }
  } catch (error) {
    if (!abort.signal.aborted) throw error;
  } finally {
    readline?.close();
    process.removeListener('SIGINT', stop);
    process.removeListener('SIGTERM', stop);
    await store.close();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    // Known errors contain fixed text; never print raw network/JSON errors or secret URLs.
    const code = typeof error?.code === 'string' && /^[A-Z][A-Z0-9_]{0,63}$/.test(error.code)
      ? error.code : 'BRIDGE_ERROR';
    const safe = error.publicMessage || error instanceof ILinkError || error instanceof McpError || error instanceof StoreError;
    console.error(`错误（${code}）：${safe ? error.message : '桥接失败，请检查参数、本地状态与配置。'}`);
    process.exitCode = 1;
  });
}
