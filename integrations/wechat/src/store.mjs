import { randomUUID } from 'node:crypto';
import { chmod, lstat, mkdir, open, readFile, rename, unlink } from 'node:fs/promises';
import { join, resolve } from 'node:path';

const MESSAGES = {
  STORE_IO: '无法读写微信桥接状态，请检查目录权限和磁盘空间。',
  STORE_INVALID: '微信桥接状态文件损坏；请保留原文件后排查。',
  STORE_VERSION: '微信桥接状态版本不受支持，请使用兼容版本。',
  STORE_CLOSED: '微信桥接状态已经关闭。',
  STORE_LOCKED: '此状态目录已被锁定；请先停止原进程，异常退出后使用 unlock。',
  STORE_LOCK_ALIVE: '原桥接进程仍存在，不能解除锁。',
  STORE_LOCK_INVALID: '锁文件格式不正确，无法确认原进程已经退出。',
  STORE_LOCK_CHANGED: '锁文件已变化，请重新检查桥接进程。',
  STORE_UNLOCK_BUSY: '已有解除锁操作，请等待它结束。',
};

export class StoreError extends Error {
  constructor(code) {
    super(MESSAGES[code] ?? MESSAGES.STORE_IO);
    this.name = 'StoreError';
    this.code = code;
  }
}

export function initialState() {
  return {
    version: 2,
    binding: null,
    gld: null,
    cursor: '',
    contextToken: null,
    session: {},
    inbox: [],
    jobs: [],
    reauthRequired: false,
  };
}

function object(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function validateState(state) {
  if (!object(state)) throw new StoreError('STORE_INVALID');
  if (state.version === 1) state = { ...state, version: 2, gld: null };
  if (state.version !== 2) throw new StoreError('STORE_VERSION');
  if (
    typeof state.cursor !== 'string'
    || !(state.contextToken === null || typeof state.contextToken === 'string')
    || !object(state.session)
    || !Array.isArray(state.inbox)
    || !Array.isArray(state.jobs)
    || typeof state.reauthRequired !== 'boolean'
    || !(state.gld === null || (object(state.gld)
      && typeof state.gld.grantId === 'string' && state.gld.grantId.trim().length > 0
      && Number.isSafeInteger(state.gld.boundAt) && state.gld.boundAt >= 0))
    || !(state.binding === null || (object(state.binding)
      && ['botId', 'ownerId', 'baseUrl', 'botToken'].every(
        key => typeof state.binding[key] === 'string' && state.binding[key].length > 0,
      )))
  ) throw new StoreError('STORE_INVALID');
  return state;
}

function parseState(content) {
  let state;
  try {
    state = JSON.parse(content);
  } catch {
    throw new StoreError('STORE_INVALID');
  }
  return validateState(state);
}

// status 只读同一次 rename 发布的完整快照，不需要打断运行中的收取进程。
export async function readState(directory) {
  const path = join(resolve(directory), 'state.json');
  try {
    if (!(await lstat(path)).isFile()) throw new StoreError('STORE_INVALID');
    return parseState(await readFile(path, 'utf8'));
  } catch (error) {
    if (error.code === 'ENOENT') return initialState();
    if (error instanceof StoreError) throw error;
    throw new StoreError('STORE_IO');
  }
}

async function readLock(path) {
  let content;
  let stat;
  try {
    stat = await lstat(path);
    if (!stat.isFile()) throw new StoreError('STORE_LOCK_INVALID');
    content = await readFile(path, 'utf8');
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    if (error instanceof StoreError) throw error;
    throw new StoreError('STORE_IO');
  }
  let record;
  try {
    record = JSON.parse(content);
  } catch {
    throw new StoreError('STORE_LOCK_INVALID');
  }
  if (!object(record) || !Number.isSafeInteger(record.pid) || record.pid <= 0
      || typeof record.owner !== 'string' || !record.owner) {
    throw new StoreError('STORE_LOCK_INVALID');
  }
  return { record, stat };
}

async function removeOwnedLock(path, owner) {
  const lock = await readLock(path);
  if (lock?.record.owner === owner) await unlink(path);
}

async function removeCreatedLock(path, identity) {
  if (!identity) return;
  try {
    const current = await lstat(path);
    if (current.ino === identity.ino && current.dev === identity.dev) await unlink(path);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
}

async function syncDirectory(directory) {
  // Windows 的目录句柄不能按 POSIX 方式 fsync；文件本身在 rename 前已同步。
  if (process.platform === 'win32') return;
  const handle = await open(directory, 'r');
  try {
    await handle.sync();
  } finally {
    await handle.close();
  }
}

export class StateStore {
  #directory;
  #owner;
  #closed = false;
  #pending = Promise.resolve();

  constructor(directory, owner, state) {
    this.#directory = directory;
    this.#owner = owner;
    this.state = state;
  }

  static async open(directory) {
    const absolute = resolve(directory);
    const lockPath = join(absolute, '.lock');
    const owner = randomUUID();
    let handle;
    let identity;
    try {
      await mkdir(absolute, { recursive: true, mode: 0o700 });
      if (process.platform !== 'win32') await chmod(absolute, 0o700);
      handle = await open(lockPath, 'wx', 0o600);
    } catch (error) {
      if (error.code === 'EEXIST') throw new StoreError('STORE_LOCKED');
      throw new StoreError('STORE_IO');
    }
    try {
      identity = await handle.stat();
      await handle.writeFile(JSON.stringify({ pid: process.pid, owner }) + '\n');
      await handle.sync();
      await handle.close();
      handle = null;
      const state = await readState(absolute);
      if (process.platform !== 'win32') {
        try {
          await chmod(join(absolute, 'state.json'), 0o600);
        } catch (error) {
          if (error.code !== 'ENOENT') throw error;
        }
      }
      return new StateStore(absolute, owner, state);
    } catch (error) {
      if (handle) await handle.close().catch(() => {});
      // 写锁记录失败时可能只留下半个 JSON；仍按本次创建的文件身份释放。
      await removeCreatedLock(lockPath, identity).catch(() => {});
      if (error instanceof StoreError) throw error;
      throw new StoreError('STORE_IO');
    }
  }

  async save(nextState = this.state) {
    if (this.#closed) throw new StoreError('STORE_CLOSED');
    let content;
    let snapshot;
    try {
      snapshot = parseState(JSON.stringify(nextState));
      content = JSON.stringify(snapshot, null, 2) + '\n';
    } catch (error) {
      if (error instanceof StoreError) throw error;
      throw new StoreError('STORE_INVALID');
    }
    const operation = this.#pending.then(async () => {
      const temporary = join(this.#directory, `.state-${randomUUID()}.tmp`);
      let handle;
      try {
        const lock = await readLock(join(this.#directory, '.lock'));
        if (lock?.record.owner !== this.#owner) throw new StoreError('STORE_LOCK_CHANGED');
        handle = await open(temporary, 'wx', 0o600);
        await handle.writeFile(content, 'utf8');
        await handle.sync();
        await handle.close();
        handle = null;
        await rename(temporary, join(this.#directory, 'state.json'));
        await syncDirectory(this.#directory);
        this.state = snapshot;
      } catch (error) {
        if (error instanceof StoreError) throw error;
        throw new StoreError('STORE_IO');
      } finally {
        if (handle) await handle.close().catch(() => {});
        await unlink(temporary).catch(() => {});
      }
    });
    this.#pending = operation.catch(() => {});
    return operation;
  }

  async close() {
    if (this.#closed) return;
    this.#closed = true;
    await this.#pending;
    try {
      await removeOwnedLock(join(this.#directory, '.lock'), this.#owner);
    } catch (error) {
      if (error instanceof StoreError) throw error;
      throw new StoreError('STORE_IO');
    }
  }
}

export async function unlockStore(directory) {
  const absolute = resolve(directory);
  const lockPath = join(absolute, '.lock');
  if (!(await readLock(lockPath))) return false;
  // 串行化显式恢复，避免两个 unlock 先后删除旧锁及刚新建的活锁。
  const recoveryPath = join(absolute, '.unlock');
  let recovery;
  try {
    recovery = await open(recoveryPath, 'wx', 0o600);
  } catch (error) {
    if (error.code === 'EEXIST') throw new StoreError('STORE_UNLOCK_BUSY');
    throw new StoreError('STORE_IO');
  }
  try {
    const lock = await readLock(lockPath);
    if (!lock) return false;
    try {
      process.kill(lock.record.pid, 0);
      throw new StoreError('STORE_LOCK_ALIVE');
    } catch (error) {
      if (error.code !== 'ESRCH') throw new StoreError('STORE_LOCK_ALIVE');
    }
    const current = await readLock(lockPath);
    if (!current || current.record.owner !== lock.record.owner
        || current.stat.ino !== lock.stat.ino || current.stat.dev !== lock.stat.dev) {
      throw new StoreError('STORE_LOCK_CHANGED');
    }
    await unlink(lockPath);
    return true;
  } catch (error) {
    if (error instanceof StoreError) throw error;
    throw new StoreError('STORE_IO');
  } finally {
    await recovery.close();
    await unlink(recoveryPath).catch(() => {});
  }
}
