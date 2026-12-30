import WebSocket, { WebSocketServer } from 'ws';
import { connect, transportOptions } from './bridge.mjs';

const key = process.env.OPENAI_API_KEY;
const model = process.env.OPENAI_MODEL;
if (!key || !model) throw new Error('Set OPENAI_API_KEY and OPENAI_MODEL');
const history = new Map();
const stop = connect(WebSocket, {
  ...transportOptions(process.env, WebSocketServer),
  token: process.env.ORCA_TOKEN,
  onError: console.error,
  async respond({ context, text, signal, attachment, progress }) {
    const id = context.session_id;
    const earlier = history.get(id) ?? [];
    const content = [{ type: 'input_text', text }];
    for (let i = 0; i < context.attachment_count; i++) {
      const { mime, data } = await attachment(i);
      if (!/^image\/(png|jpeg|webp|gif)$/.test(mime)) throw new Error('Unsupported image');
      content.push({ type: 'input_image', image_url: `data:${mime};base64,${data}`, detail: 'auto' });
    }
    await progress('正在等待 ChatGPT 回复…').catch(() => {});
    const response = await fetch('https://api.openai.com/v1/responses', {
      method: 'POST', signal, redirect: 'error',
      headers: { Authorization: `Bearer ${key}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({ model, store: false, input: [...earlier, { role: 'user', content }] }),
    });
    if (!response.ok) throw new Error(`OpenAI HTTP ${response.status}`);
    const result = await response.json();
    const answer = (result.output ?? []).filter(item => item.type === 'message' && item.role === 'assistant')
      .flatMap(item => item.content ?? []).filter(item => item.type === 'output_text' || item.type === 'refusal')
      .map(item => item.text ?? item.refusal).join('\n');
    if (!answer.trim()) throw new Error('OpenAI returned no answer');
    history.delete(id);
    history.set(id, [...earlier, { role: 'user', content: text }, { role: 'assistant', content: answer }].slice(-12));
    if (history.size > 64) history.delete(history.keys().next().value);
    return answer;
  },
});
process.once('SIGINT', stop);
process.once('SIGTERM', stop);
