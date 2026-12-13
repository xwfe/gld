import { createHash } from 'node:crypto';

export function messageKey(botId, ownerId, messageId) {
  return createHash('sha256').update(JSON.stringify([botId, ownerId, messageId])).digest('hex');
}

export function inboundEnvelope(msg, { botId, ownerId }, onInvalidId) {
  if (!msg || msg.message_type !== 1 || msg.from_user_id !== ownerId || msg.group_id
    || (msg.message_state !== undefined && msg.message_state !== 2)) return null;

  const messageId = typeof msg.message_id === 'string' ? msg.message_id
    : Number.isSafeInteger(msg.message_id) ? String(msg.message_id) : '';
  if (!/^\d+$/.test(messageId)) {
    onInvalidId?.();
    return null;
  }

  const items = Array.isArray(msg.item_list) ? msg.item_list : [];
  const content = items.filter((item) => item.type === 1 && typeof item.text_item?.text === 'string')
    .map((item) => item.text_item.text).join('\n').trim();
  return {
    channel: 'wechat', accountId: botId, conversationId: ownerId, senderId: msg.from_user_id,
    messageId, requestId: messageKey(botId, ownerId, messageId), content,
    replyRef: typeof msg.context_token === 'string' && msg.context_token ? msg.context_token : null,
  };
}
