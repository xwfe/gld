import { randomBytes } from 'node:crypto';

export const OFFICIAL_ORIGIN = 'https://ilinkai.weixin.qq.com';
export const CHANNEL_VERSION = '3.0.0-beta-1/gld-0.10.1';
export const TEXT_CHUNK_LIMIT = 4000;

const CLIENT_VERSION = String(3 << 16);
const BASE_INFO = { channel_version: CHANNEL_VERSION, bot_agent: 'GLD/0.10.1' };

export class ILinkError extends Error {
  constructor(message, { code = 'ILINK_ERROR', retryable = false, outcomeUnknown = false, apiCode } = {}) {
    super(message);
    this.name = 'ILinkError';
    this.code = code;
    this.retryable = retryable;
    this.outcomeUnknown = outcomeUnknown;
    if (apiCode !== undefined) this.apiCode = apiCode;
  }
}

function invalid(message) {
  return new ILinkError(message, { code: 'INVALID_ARGUMENT' });
}

function nonempty(value, name) {
  if (typeof value !== 'string' || !value.trim()) throw invalid(name + ' must be nonempty');
  return value;
}

export function validateApiOrigin(value) {
  // 不让登录回包中的地址把 Bot 凭据带到其他站点，也不接受隐含路径。
  if (typeof value !== 'string' || !/^https:\/\/[^/?#\\\s]+\/?$/i.test(value)) {
    throw invalid('iLink origin must be an official HTTPS origin');
  }
  let url;
  try {
    url = new URL(value);
  } catch {
    throw invalid('iLink origin must be an official HTTPS origin');
  }
  if (
    (url.hostname !== 'weixin.qq.com' && !url.hostname.endsWith('.weixin.qq.com')) ||
    url.protocol !== 'https:' || url.username || url.password || url.port ||
    url.pathname !== '/' || url.search || url.hash
  ) {
    throw invalid('iLink origin must be an official HTTPS origin');
  }
  return url.origin;
}

function parseResponse(raw) {
  // uint64 ID 不能先经过 JS number 舍入；旧 Node 缺 source 时只接受安全整数。
  return JSON.parse(raw, (key, value, context) => {
    if (key === 'message_id' && typeof value === 'number') {
      const source = context?.source;
      if (source && /^(0|[1-9]\d*)$/.test(source)) return source;
      if (!source && Number.isSafeInteger(value) && value >= 0) return String(value);
      throw new Error('Invalid message identifier');
    }
    return value;
  });
}

export class ILinkClient {
  #origin;
  #token;
  #fetch;

  constructor({ baseUrl = OFFICIAL_ORIGIN, token = '', fetchImpl = globalThis.fetch } = {}) {
    this.#origin = validateApiOrigin(baseUrl);
    if (typeof token !== 'string' || /[\r\n]/.test(token)) throw invalid('Invalid bot token');
    if (typeof fetchImpl !== 'function') throw invalid('fetchImpl must be a function');
    this.#token = token.trim();
    this.#fetch = fetchImpl;
  }

  async createQr({ localTokens = [] } = {}) {
    if (!Array.isArray(localTokens) || localTokens.length > 10 ||
      localTokens.some((token) => typeof token !== 'string' || !token.trim() || /[\r\n]/.test(token))) {
      throw invalid('localTokens must contain at most ten nonempty bot tokens');
    }
    const response = await this.#request('ilink/bot/get_bot_qrcode?bot_type=3', {
      origin: OFFICIAL_ORIGIN,
      authenticated: false,
      body: { local_token_list: localTokens },
    });
    if (typeof response.qrcode !== 'string' || !response.qrcode ||
      typeof response.qrcode_img_content !== 'string' || !response.qrcode_img_content) {
      throw new ILinkError('iLink returned an invalid QR response', { code: 'INVALID_RESPONSE' });
    }
    return response;
  }

  async qrStatus(qrcode, { verifyCode, signal } = {}) {
    nonempty(qrcode, 'qrcode');
    const query = new URLSearchParams({ qrcode });
    if (verifyCode !== undefined) {
      if (typeof verifyCode !== 'string' || !/^\d+$/.test(verifyCode)) throw invalid('verifyCode must contain digits');
      query.set('verify_code', verifyCode);
    }
    const response = await this.#request('ilink/bot/get_qrcode_status?' + query, {
      method: 'GET', authenticated: false, timeoutMs: 35000, signal,
    });
    if (typeof response.status !== 'string' || !response.status) {
      throw new ILinkError('iLink returned an invalid QR status', { code: 'INVALID_RESPONSE' });
    }
    return response;
  }

  getUpdates(cursor = '', { signal } = {}) {
    if (typeof cursor !== 'string') throw invalid('cursor must be a string');
    return this.#request('ilink/bot/getupdates', {
      body: { get_updates_buf: cursor, base_info: BASE_INFO }, timeoutMs: 35000, signal,
    });
  }

  async sendText({ to, text, contextToken, clientId }, { signal } = {}) {
    nonempty(to, 'to');
    nonempty(text, 'text');
    nonempty(contextToken, 'contextToken');
    nonempty(clientId, 'clientId');
    if (Array.from(text).length > TEXT_CHUNK_LIMIT) throw invalid('Text exceeds the 4000-character chunk limit');
    const response = await this.#request('ilink/bot/sendmessage', {
      body: {
        msg: {
          from_user_id: '', to_user_id: to, client_id: clientId,
          message_type: 2, message_state: 2, context_token: contextToken,
          item_list: [{ type: 1, text_item: { text } }],
        },
        base_info: BASE_INFO,
      },
      sending: true, signal,
    });
    if (response.ret !== 0 && !(typeof response.message_id === 'string' && response.message_id)) {
      throw new ILinkError('iLink did not acknowledge the send', { code: 'INVALID_RESPONSE', outcomeUnknown: true });
    }
    return response;
  }

  notify(event, { signal } = {}) {
    if (event !== 'start' && event !== 'stop') throw invalid('notify event must be start or stop');
    return this.#request('ilink/bot/msg/notify' + event, { body: { base_info: BASE_INFO }, signal });
  }

  async #request(endpoint, {
    method = 'POST', body, authenticated = true, timeoutMs = 15000, signal,
    origin = this.#origin, sending = false,
  } = {}) {
    if (authenticated && !this.#token) throw new ILinkError('Bot login is required', { code: 'REAUTH_REQUIRED' });
    if (signal?.aborted) throw new ILinkError('iLink request cancelled before sending', { code: 'ABORTED' });
    const headers = { 'iLink-App-Id': 'bot', 'iLink-App-ClientVersion': CLIENT_VERSION };
    if (method === 'POST') {
      headers['Content-Type'] = 'application/json';
      headers.AuthorizationType = 'ilink_bot_token';
      headers['X-WECHAT-UIN'] = Buffer.from(String(randomBytes(4).readUInt32BE(0))).toString('base64');
    }
    if (authenticated) headers.Authorization = 'Bearer ' + this.#token;
    const deadline = AbortSignal.timeout(timeoutMs);
    const requestSignal = signal ? AbortSignal.any([signal, deadline]) : deadline;
    let response;
    let raw;
    try {
      response = await this.#fetch(origin + '/' + endpoint, {
        method, headers, ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        signal: requestSignal,
        // HTTP 跳转不是 iLink 的扫码状态跳转；此处禁止把凭据跟随到其他地址。
        redirect: 'error',
      });
      if (response.ok) raw = await response.text();
    } catch (error) {
      const timedOut = deadline.aborted || error?.name === 'TimeoutError';
      const code = signal?.aborted ? 'ABORTED' : timedOut ? 'TIMEOUT' : 'NETWORK_ERROR';
      throw new ILinkError('iLink request failed (' + code + ')', {
        code, retryable: !sending && code !== 'ABORTED', outcomeUnknown: sending,
      });
    }
    if (!response.ok) {
      throw new ILinkError('iLink HTTP request failed (' + response.status + ')', {
        code: 'HTTP_' + response.status,
        retryable: !sending && (response.status === 429 || response.status >= 500),
        outcomeUnknown: sending && response.status >= 500,
      });
    }
    let result;
    try {
      result = parseResponse(raw);
      if (!result || typeof result !== 'object' || Array.isArray(result)) throw new Error('Invalid response object');
      for (const name of ['ret', 'errcode']) {
        if (result[name] != null && !Number.isInteger(result[name])) throw new Error('Invalid return code');
      }
    } catch {
      throw new ILinkError('iLink returned invalid JSON or response fields', {
        code: 'INVALID_RESPONSE', retryable: !sending, outcomeUnknown: sending,
      });
    }
    const errors = [result.ret, result.errcode].filter((code) => code != null && code !== 0);
    if (errors.length) {
      const expired = errors.includes(-14);
      throw new ILinkError(expired ? 'WeChat session expired; log in again' : 'iLink rejected the request', {
        code: expired ? 'REAUTH_REQUIRED' : 'API_ERROR',
        apiCode: expired ? -14 : errors[0],
        retryable: !sending && !expired,
      });
    }
    return result;
  }
}
