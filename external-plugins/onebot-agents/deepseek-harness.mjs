import WebSocket, { WebSocketServer } from 'ws';
import { DeepSeekHarness } from '@deepseek-ai/dsh-sdk-client';
import { connect, transportOptions } from './bridge.mjs';
import { isAbsolute } from 'node:path';

const { DSH_HOME, DSH_PROVIDER, DSH_MODEL } = process.env;
if (!DSH_HOME || !isAbsolute(DSH_HOME) || !DSH_PROVIDER || !DSH_MODEL) {
  throw new Error('Set absolute DSH_HOME, DSH_PROVIDER and DSH_MODEL');
}
const harness = new DeepSeekHarness({ profile: 'sdk', dshHome: DSH_HOME, provider: DSH_PROVIDER, model: DSH_MODEL, approvalRequests: true });
harness.client.start();
harness.client.onRequest(async (method) => {
  if (method === 'approval/request') return { outcome: 'rejected' };
  throw new Error('Unsupported Harness request');
});
const sessions = new Map();
const active = new Set();
const stop = connect(WebSocket, {
  ...transportOptions(process.env, WebSocketServer),
  token: process.env.ORCA_TOKEN,
  onError: console.error,
  async respond({ context, text, signal, attachment, progress }) {
    const id = context.session_id;
    if (!sessions.has(id)) {
      if (sessions.size >= 64) throw new Error('Session limit reached; restart the bridge');
      sessions.set(id, harness.session());
    }
    // A transport message must enter as conversation text, not a Harness slash command.
    const blocks = [{ type: 'text', text: `来自 Blue Orca Home 的聊天消息：\n${text}` }];
    for (let i = 0; i < context.attachment_count; i++) {
      const { mime, data } = await attachment(i);
      blocks.push({ type: 'image', mimeType: mime, data });
    }
    await progress('正在等待 DeepSeek Harness 回复…').catch(() => {});
    signal.throwIfAborted();
    if (active.has(id)) throw new Error('This Harness session is still running');
    active.add(id);
    try {
      const result = await sessions.get(id).run(blocks);
      signal.throwIfAborted();
      return result.finalResponse;
    } finally { active.delete(id); }
  },
});
async function close() { stop(); await harness.close(); }
process.once('SIGINT', close);
process.once('SIGTERM', close);
