import assert from 'node:assert/strict';
import test from 'node:test';
import { messageKey } from '../src/bridge.mjs';

test('inbound envelope accepts only completed owner direct messages with exact decimal IDs', async () => {
  const { inboundEnvelope } = await import('../src/envelope.mjs');
  const binding = { botId: 'bot', ownerId: 'owner' };
  const msg = {
    from_user_id: 'owner', message_type: 1, message_state: 2,
    message_id: '18446744073709551615', context_token: 'reply-secret',
    item_list: [{ type: 1, text_item: { text: ' /projects ' } }],
  };
  for (const fields of [
    { from_user_id: 'other', senderId: 'owner' },
    { group_id: 'group' },
    { message_type: 2 },
    { message_state: 1 },
    { message_id: 2 ** 53 },
  ]) assert.equal(inboundEnvelope({ ...msg, ...fields }, binding), null);

  assert.deepEqual(inboundEnvelope(msg, binding), {
    channel: 'wechat', accountId: 'bot', conversationId: 'owner', senderId: 'owner',
    messageId: msg.message_id, requestId: messageKey('bot', 'owner', msg.message_id),
    content: '/projects', replyRef: 'reply-secret',
  });
  assert.equal(inboundEnvelope(msg, binding).requestId,
    'b530d9b0215f960477f7bca4331f80dca128457fea108c08ebc47a414474b2bf');
  assert.equal(inboundEnvelope({ ...msg, message_state: undefined, message_id: 123 }, binding).messageId, '123');
});
