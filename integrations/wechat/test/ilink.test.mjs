import assert from 'node:assert/strict';
import test from 'node:test';
import { inspect } from 'node:util';
import { CHANNEL_VERSION, ILinkClient, ILinkError, OFFICIAL_ORIGIN, TEXT_CHUNK_LIMIT, validateApiOrigin } from '../src/ilink.mjs';

const secret = 'fixture-bot-secret';
const message = { to: 'peer@im.wechat', text: '你好', contextToken: 'fixture-context-secret', clientId: 'fixture-request' };

function fixture(responses) {
  const calls = [];
  const client = new ILinkClient({
    token: secret,
    fetchImpl: async (url, options) => {
      calls.push({ url, ...options });
      const next = responses.shift();
      if (next instanceof Error) throw next;
      return next instanceof Response ? next : new Response(typeof next === 'string' ? next : JSON.stringify(next), {
        headers: { 'Content-Type': 'application/json' },
      });
    },
  });
  return { client, calls };
}

function body(call) { return JSON.parse(call.body); }

test('only official HTTPS origins are accepted and normalized', () => {
  assert.equal(validateApiOrigin(OFFICIAL_ORIGIN + '/'), OFFICIAL_ORIGIN);
  assert.equal(validateApiOrigin('https://WEIXIN.QQ.COM:443/'), 'https://weixin.qq.com');
  assert.equal(validateApiOrigin('https://regional.weixin.qq.com'), 'https://regional.weixin.qq.com');
  for (const url of [
    'http://ilinkai.weixin.qq.com', 'https://weixin.qq.com.evil.example', 'https://evilweixin.qq.com',
    'https://user:pass@ilinkai.weixin.qq.com', 'https://ilinkai.weixin.qq.com:8443',
    'https://ilinkai.weixin.qq.com/api', 'https://ilinkai.weixin.qq.com/a/..',
    'https://ilinkai.weixin.qq.com?token=secret', 'https://ilinkai.weixin.qq.com#secret',
    'https://ilinkai.weixin.qq.com?', 'https://ilinkai.weixin.qq.com#',
    'ilinkai.weixin.qq.com', 'https://127.0.0.1', 'https://ilinkai.weixin.qq.com./',
    'https://ilinkai.weixin.qq.com\\evil', 'https://ilinkai.weixin.qq.com\n',
  ]) {
    assert.throws(() => validateApiOrigin(url), { code: 'INVALID_ARGUMENT' }, url);
  }
});

test('current self-binding QR uses fixed origin POST and omits credentials and base_info', async () => {
  const calls = [];
  const client = new ILinkClient({
    token: secret, baseUrl: 'https://regional.weixin.qq.com',
    fetchImpl: async (url, options) => {
      calls.push({ url, ...options });
      return Response.json({ qrcode: 'qr-handle', qrcode_img_content: 'https://weixin.qq.com/qr' });
    },
  });
  await client.createQr();
  assert.equal(calls[0].url, OFFICIAL_ORIGIN + '/ilink/bot/get_bot_qrcode?bot_type=3');
  assert.equal(calls[0].method, 'POST');
  assert.deepEqual(body(calls[0]), { local_token_list: [] });
  assert.equal(calls[0].headers.Authorization, undefined);
  assert.equal(calls[0].headers.AuthorizationType, 'ilink_bot_token');
  assert.equal(calls[0].headers['iLink-App-Id'], 'bot');
  assert.equal(calls[0].headers['iLink-App-ClientVersion'], '196608');
  assert.equal(calls[0].redirect, 'error');
  assert.ok(!JSON.stringify(calls).includes(secret));
});

test('QR local token list is bounded and may be empty', async () => {
  const { client, calls } = fixture([{ qrcode: 'qr', qrcode_img_content: 'image' }]);
  await client.createQr({ localTokens: ['existing-token'] });
  assert.deepEqual(body(calls[0]), { local_token_list: ['existing-token'] });
  await assert.rejects(client.createQr({ localTokens: new Array(11).fill('token') }), { code: 'INVALID_ARGUMENT' });
  await assert.rejects(client.createQr({ localTokens: [''] }), { code: 'INVALID_ARGUMENT' });
  assert.equal(calls.length, 1);
});

test('QR polling supports phone PIN and sends only application headers', async () => {
  const { client, calls } = fixture([
    { status: 'confirmed_but_need_verifycode' },
    { status: 'scaned' },
    { status: 'scaned_but_redirect', redirect_host: 'regional.weixin.qq.com' },
    { status: 'binded_redirect' },
  ]);
  await client.qrStatus('qr&private=1');
  await client.qrStatus('qr&private=1', { verifyCode: '012345' });
  assert.equal(new URL(calls[0].url).searchParams.get('qrcode'), 'qr&private=1');
  assert.equal(new URL(calls[0].url).searchParams.has('verify_code'), false);
  assert.equal(new URL(calls[1].url).searchParams.get('verify_code'), '012345');
  assert.equal(calls[0].method, 'GET');
  assert.equal(calls[0].body, undefined);
  assert.deepEqual(calls[0].headers, { 'iLink-App-Id': 'bot', 'iLink-App-ClientVersion': '196608' });
  assert.equal((await client.qrStatus('qr')).redirect_host, 'regional.weixin.qq.com');
  assert.equal((await client.qrStatus('qr')).status, 'binded_redirect');
});

test('updates preserve cursor and uint64 IDs beyond Number.MAX_SAFE_INTEGER', async () => {
  const { client, calls } = fixture([
    '{"ret":0,"errcode":null,"msgs":[{"message_id":18446744073709551615},{"message_id":9007199254740993},{"message_id":7},{"message_id":"000123"}],"get_updates_buf":"next-cursor"}',
  ]);
  const result = await client.getUpdates('previous-cursor');
  assert.deepEqual(result.msgs.map((item) => item.message_id), ['18446744073709551615', '9007199254740993', '7', '000123']);
  assert.equal(result.get_updates_buf, 'next-cursor');
  assert.deepEqual(body(calls[0]), {
    get_updates_buf: 'previous-cursor',
    base_info: { channel_version: CHANNEL_VERSION, bot_agent: 'GLD/0.10.1' },
  });
  assert.equal(calls[0].headers.Authorization, 'Bearer ' + secret);
  const uin = Buffer.from(calls[0].headers['X-WECHAT-UIN'], 'base64').toString();
  assert.match(uin, /^\d+$/);
  assert.ok(Number(uin) <= 0xffffffff);
});

test('text replies carry the inbound context and accept message_id-only acknowledgements', async () => {
  const { client, calls } = fixture(['{"message_id":18446744073709551615}', { ret: 0 }]);
  assert.deepEqual(await client.sendText(message), { message_id: '18446744073709551615' });
  await client.sendText(message);
  assert.equal(calls[0].url, OFFICIAL_ORIGIN + '/ilink/bot/sendmessage');
  assert.deepEqual(body(calls[0]), {
    msg: {
      from_user_id: '', to_user_id: message.to, client_id: message.clientId,
      message_type: 2, message_state: 2, context_token: message.contextToken,
      item_list: [{ type: 1, text_item: { text: message.text } }],
    },
    base_info: { channel_version: CHANNEL_VERSION, bot_agent: 'GLD/0.10.1' },
  });
});

test('missing reply fields and overlong text fail before any request', async () => {
  const { client, calls } = fixture([]);
  for (const field of ['to', 'text', 'contextToken', 'clientId']) {
    await assert.rejects(client.sendText({ ...message, [field]: '' }), { code: 'INVALID_ARGUMENT', outcomeUnknown: false });
  }
  await assert.rejects(client.sendText({ ...message, text: '🙂'.repeat(TEXT_CHUNK_LIMIT + 1) }), { code: 'INVALID_ARGUMENT' });
  assert.equal(calls.length, 0);
});

test('the chunk boundary counts Unicode code points', async () => {
  const { client, calls } = fixture([{ ret: 0 }]);
  await client.sendText({ ...message, text: '🙂'.repeat(TEXT_CHUNK_LIMIT) });
  assert.equal(Array.from(body(calls[0]).msg.item_list[0].text_item.text).length, TEXT_CHUNK_LIMIT);
});

test('both ret and errcode map session expiration without exposing errmsg', async () => {
  for (const result of [
    { ret: -14, errmsg: secret },
    { ret: 0, errcode: -14, errmsg: secret },
    { ret: -2, errcode: -14, errmsg: secret },
  ]) {
    const { client } = fixture([result]);
    await assert.rejects(client.getUpdates(''), (error) => {
      assert.ok(error instanceof ILinkError);
      assert.equal(error.code, 'REAUTH_REQUIRED');
      assert.equal(error.apiCode, -14);
      assert.equal(error.retryable, false);
      assert.ok(!inspect(error).includes(secret));
      return true;
    });
  }
});

test('send rejections remain definite and are never retried automatically', async () => {
  const { client, calls } = fixture([{ ret: -2, errmsg: 'rate limited: ' + secret }]);
  await assert.rejects(client.sendText(message), { code: 'API_ERROR', apiCode: -2, retryable: false, outcomeUnknown: false });
  assert.equal(calls.length, 1);
});

test('send transport timeouts and body read failures report unknown outcomes', async () => {
  for (const failure of [
    new Error('https://bad.example/?token=' + secret),
    new DOMException('token=' + secret, 'TimeoutError'),
  ]) {
    const { client, calls } = fixture([failure]);
    await assert.rejects(client.sendText(message), (error) => {
      assert.equal(error.outcomeUnknown, true);
      assert.equal(error.retryable, false);
      assert.equal(error.code, failure.name === 'TimeoutError' ? 'TIMEOUT' : 'NETWORK_ERROR');
      assert.ok(!inspect(error).includes(secret));
      assert.equal(error.cause, undefined);
      return true;
    });
    assert.equal(calls.length, 1);
  }
  const client = new ILinkClient({ token: secret, fetchImpl: async () => ({
    ok: true, text: async () => { throw new Error(secret); },
  }) });
  await assert.rejects(client.sendText(message), { outcomeUnknown: true, retryable: false });
});

test('HTTP errors distinguish safe read retry from an uncertain send', async () => {
  const read = fixture([new Response(secret, { status: 503 })]);
  await assert.rejects(read.client.getUpdates(''), { code: 'HTTP_503', retryable: true, outcomeUnknown: false });
  const send = fixture([new Response(secret, { status: 503 })]);
  await assert.rejects(send.client.sendText(message), (error) => {
    assert.equal(error.code, 'HTTP_503');
    assert.equal(error.outcomeUnknown, true);
    assert.equal(error.retryable, false);
    assert.ok(!inspect(error).includes(secret));
    return true;
  });
  const limited = fixture([new Response(secret, { status: 429 })]);
  await assert.rejects(limited.client.sendText(message), { code: 'HTTP_429', retryable: false });
});

test('bad response JSON or missing send acknowledgement never claims success', async () => {
  for (const result of [secret, [], null, {}, { ret: '0' }]) {
    const { client } = fixture([result]);
    await assert.rejects(client.sendText(message), (error) => {
      assert.equal(error.code, 'INVALID_RESPONSE');
      assert.equal(error.outcomeUnknown, true);
      assert.equal(error.retryable, false);
      assert.ok(!inspect(error).includes(secret));
      return true;
    });
  }
});

test('already-cancelled send does not call the transport and is not unknown', async () => {
  const { client, calls } = fixture([]);
  const controller = new AbortController();
  controller.abort(new Error(secret));
  await assert.rejects(client.sendText(message, { signal: controller.signal }), {
    code: 'ABORTED', outcomeUnknown: false, retryable: false,
  });
  assert.equal(calls.length, 0);
});

test('notifications use authenticated lifecycle endpoints', async () => {
  const { client, calls } = fixture([{ ret: 0 }, { ret: 0 }]);
  await client.notify('start');
  await client.notify('stop');
  assert.deepEqual(calls.map((call) => new URL(call.url).pathname), ['/ilink/bot/msg/notifystart', '/ilink/bot/msg/notifystop']);
  assert.equal(calls[0].headers.Authorization, 'Bearer ' + secret);
  assert.deepEqual(body(calls[0]), { base_info: { channel_version: CHANNEL_VERSION, bot_agent: 'GLD/0.10.1' } });
  assert.throws(() => client.notify('invalid'), { code: 'INVALID_ARGUMENT' });
});

test('no-token clients cannot poll or send; instance inspection hides the bot token', async () => {
  const calls = [];
  const client = new ILinkClient({ fetchImpl: async (...args) => { calls.push(args); } });
  await assert.rejects(client.getUpdates(''), { code: 'REAUTH_REQUIRED' });
  await assert.rejects(client.sendText(message), { code: 'REAUTH_REQUIRED' });
  assert.equal(calls.length, 0);
  assert.ok(!inspect(new ILinkClient({ token: secret })).includes(secret));
  assert.ok(!JSON.stringify(new ILinkClient({ token: secret })).includes(secret));
});
