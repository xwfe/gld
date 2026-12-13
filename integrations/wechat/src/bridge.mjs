import { createHash } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import { TEXT_CHUNK_LIMIT } from './ilink.mjs';

const FINISHED = new Set(['sent', 'failed', 'ignored']);
const ACTIVE_JOBS = new Set(['dispatching', 'running', 'waiting_local_approval', 'starting', 'queued']);
const RECEIPT_LIMIT = 256;

export function messageKey(botId, ownerId, messageId) {
  return createHash('sha256').update(JSON.stringify([botId, ownerId, messageId])).digest('hex');
}

function codeOf(error) {
  return typeof error?.code === 'string' && /^[A-Z][A-Z0-9_]{0,63}$/.test(error.code)
    ? error.code : 'BRIDGE_ERROR';
}

function chunks(text) {
  const chars = Array.from(String(text || '操作已处理。'));
  const result = [];
  for (let start = 0; start < chars.length; start += TEXT_CHUNK_LIMIT) {
    result.push(chars.slice(start, start + TEXT_CHUNK_LIMIT).join(''));
  }
  return result;
}

function compact(state) {
  const completed = state.inbox.filter((entry) => FINISHED.has(entry.status));
  const retained = new Set(completed.slice(-RECEIPT_LIMIT).map((entry) => entry.key));
  state.inbox = state.inbox.filter((entry) => !FINISHED.has(entry.status) || retained.has(entry.key));
  const done = state.jobs.filter((job) => !ACTIVE_JOBS.has(job.state));
  const keepJobs = new Set(done.slice(-32).map((job) => `${job.workspaceId}:${job.taskId}`));
  state.jobs = state.jobs.filter((job) => ACTIVE_JOBS.has(job.state)
    || keepJobs.has(`${job.workspaceId}:${job.taskId}`));
  return state;
}

/** Transport receipts only; GLD remains the owner of task and approval state. */
export class WechatBridge {
  constructor({ store, ilink, commands, log = () => {}, now = Date.now }) {
    this.store = store;
    this.ilink = ilink;
    this.commands = commands;
    this.log = log;
    this.now = now;
    this.nextJobPoll = 0;
  }

  async recover() {
    const state = structuredClone(this.store.state);
    let changed = false;
    for (const entry of state.inbox) {
      if (entry.status === 'processing' || entry.status === 'sending') {
        entry.error = entry.status === 'processing' ? 'EXECUTION_OUTCOME_UNKNOWN' : 'SEND_OUTCOME_UNKNOWN';
        entry.status = 'outcome_unknown';
        changed = true;
      }
    }
    if (changed) {
      await this.store.save(state);
      this.log('recovered_unknown');
    }
  }

  async receive(updates) {
    if (!Array.isArray(updates.msgs ?? [])
      || (updates.get_updates_buf !== undefined && typeof updates.get_updates_buf !== 'string')) {
      throw Object.assign(new Error('微信消息批次格式无效。'), { code: 'INVALID_UPDATES' });
    }
    const state = structuredClone(this.store.state);
    const { botId, ownerId } = state.binding;
    const known = new Set(state.inbox.map((entry) => entry.key));
    for (const msg of updates.msgs ?? []) {
      // One GLD token represents one caller, so other senders never share this bridge.
      if (!msg || msg.message_type !== 1 || msg.from_user_id !== ownerId || msg.group_id
        || (msg.message_state !== undefined && msg.message_state !== 2)) continue;
      const id = typeof msg.message_id === 'string' ? msg.message_id
        : Number.isSafeInteger(msg.message_id) ? String(msg.message_id) : '';
      if (!/^\d+$/.test(id)) {
        this.log('ignored_message_without_id');
        continue;
      }
      const key = messageKey(botId, ownerId, id);
      if (known.has(key)) continue;
      const contextToken = typeof msg.context_token === 'string' && msg.context_token
        ? msg.context_token : state.contextToken;
      const items = Array.isArray(msg.item_list) ? msg.item_list : [];
      const text = items.filter((item) => item.type === 1 && typeof item.text_item?.text === 'string')
        .map((item) => item.text_item.text).join('\n').trim();
      const entry = { key, messageId: id, contextToken, text, status: 'pending', createdAt: this.now() };
      if (!contextToken) {
        entry.status = 'failed';
        entry.error = 'CONTEXT_REQUIRED';
        this.log('context_required');
      } else {
        state.contextToken = contextToken;
        if (!text) {
          entry.status = 'ready';
          entry.reply = '当前桥接支持私聊文本。请发送文字，或发送 /help 查看用法。';
        }
      }
      known.add(key);
      state.inbox.push(entry);
    }
    if (updates.get_updates_buf) state.cursor = updates.get_updates_buf;
    // Inbox and cursor are one atomic file: a crash cannot acknowledge work before saving it.
    await this.store.save(compact(state));
  }

  async updateEntry(key, change, changeState) {
    const state = structuredClone(this.store.state);
    const entry = state.inbox.find((item) => item.key === key);
    if (!entry) throw new Error('消息记录不存在。');
    Object.assign(entry, change);
    changeState?.(state);
    await this.store.save(compact(state));
  }

  async drain({ signal } = {}) {
    for (const key of this.store.state.inbox
      .filter((item) => item.status === 'pending' || item.status === 'ready').map((item) => item.key)) {
      if (signal?.aborted) return;
      let entry = this.store.state.inbox.find((item) => item.key === key);
      if (entry.status === 'pending') {
        await this.updateEntry(key, { status: 'processing' });
        let result;
        try {
          result = await this.commands.handle(entry.text, structuredClone(this.store.state.session), {
            messageKey: key, signal,
          });
        } catch (error) {
          const code = codeOf(error);
          if (error.outcomeUnknown) {
            // Do not call start/stop again after losing its HTTP reply.
            await this.updateEntry(key, { status: 'outcome_unknown', error: code }, (state) => {
              state.inbox.push({
                key: messageKey(state.binding.botId, state.binding.ownerId, `unknown:${key}`),
                status: 'ready', text: '', contextToken: entry.contextToken, createdAt: this.now(),
                reply: `GLD 请求结果未知（${code}），可能已经执行。请先用 /tasks 查询任务；桥接不会自动重复派发。`,
              });
            });
            this.log('execution_unknown', code);
            continue;
          }
          result = { text: `GLD 返回错误（${code}）。请检查授权或项目设置后发送新指令。`,
            session: this.store.state.session };
        }
        await this.updateEntry(key, { status: 'ready', reply: result.text, nextChunk: 0 }, (state) => {
          state.session = result.session;
          if (result.job) {
            const index = state.jobs.findIndex((job) => job.workspaceId === result.job.workspaceId
              && job.taskId === result.job.taskId);
            if (index === -1) state.jobs.push(result.job);
            else state.jobs[index] = result.job;
          }
        });
        entry = this.store.state.inbox.find((item) => item.key === key);
      }
      await this.deliver(entry, { signal });
    }
  }

  async deliver(entry, { signal } = {}) {
    const parts = chunks(entry.reply);
    for (let index = entry.nextChunk ?? 0; index < parts.length; index += 1) {
      if (signal?.aborted) return;
      await this.updateEntry(entry.key, { status: 'sending', nextChunk: index });
      try {
        await this.ilink.sendText({
          to: this.store.state.binding.ownerId,
          text: parts[index],
          contextToken: entry.contextToken,
          clientId: `gld_${entry.key.slice(0, 32)}_${index}`,
        }, { signal });
      } catch (error) {
        const code = codeOf(error);
        await this.updateEntry(entry.key, {
          status: error.outcomeUnknown ? 'outcome_unknown' : 'failed', error: code,
        }, (state) => { if (code === 'REAUTH_REQUIRED') state.reauthRequired = true; });
        this.log('reply_failed', code);
        if (code === 'REAUTH_REQUIRED') throw error;
        return;
      }
      await this.updateEntry(entry.key, {
        status: index + 1 === parts.length ? 'sent' : 'ready', nextChunk: index + 1,
      });
    }
  }

  async pollJobs({ signal } = {}) {
    if (this.now() < this.nextJobPoll) return;
    this.nextJobPoll = this.now() + 10_000;
    for (const job of this.store.state.jobs.filter((item) => ACTIVE_JOBS.has(item.state))) {
      if (signal?.aborted) return;
      let result;
      try {
        result = await this.commands.pollJob(job, { signal });
      } catch (error) {
        this.log('job_poll_failed', codeOf(error));
        continue;
      }
      if (result.job.state === job.state) continue;
      const state = structuredClone(this.store.state);
      const index = state.jobs.findIndex((item) => item.workspaceId === job.workspaceId && item.taskId === job.taskId);
      state.jobs[index] = result.job;
      const key = messageKey(state.binding.botId, state.binding.ownerId,
        `job:${job.workspaceId}:${job.taskId}:${result.job.state}`);
      if (!state.inbox.some((entry) => entry.key === key)) {
        state.inbox.push({ key, status: 'ready', text: '', reply: result.text,
          contextToken: state.contextToken, nextChunk: 0, createdAt: this.now() });
      }
      await this.store.save(compact(state));
    }
  }

  async run({ signal } = {}) {
    await this.recover();
    await this.drain({ signal });
    let failures = 0;
    while (!signal?.aborted) {
      await this.pollJobs({ signal });
      await this.drain({ signal });
      try {
        const updates = await this.ilink.getUpdates(this.store.state.cursor, { signal });
        await this.receive(updates);
        await this.drain({ signal });
        failures = 0;
        // A backend that immediately returns empty batches must not create a busy loop.
        if (!(updates.msgs?.length)) await delay(500, undefined, { signal });
      } catch (error) {
        if (signal?.aborted) return;
        if (error.code === 'REAUTH_REQUIRED') {
          await this.store.save({ ...this.store.state, reauthRequired: true });
          throw error;
        }
        if (!error.retryable) throw error;
        failures += 1;
        this.log('receive_retry', codeOf(error));
        try {
          await delay(Math.min(30_000, 1_000 * 2 ** Math.min(failures - 1, 5)), undefined, { signal });
        } catch (abort) {
          if (signal?.aborted) return;
          throw abort;
        }
      }
    }
  }
}
