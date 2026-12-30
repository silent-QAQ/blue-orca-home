import assert from 'node:assert/strict';
import { once } from 'node:events';
import test from 'node:test';
import WebSocket, { WebSocketServer } from 'ws';
import { connect } from './bridge.mjs';

test('reverse listener rejects invalid credentials and routes an authenticated reply', { timeout: 5000 }, async () => {
  const token = 'fixture-token-1234567890';
  const { promise, resolve } = Promise.withResolvers();
  const stop = connect(WebSocket, { WebSocketServer, token,
    listen: { host: '127.0.0.1', port: 0, onListening: resolve },
    async respond({ text, context }) {
      assert.equal(context.session_id, 'mobile');
      return `reply: ${text}`;
    },
  });
  try {
    const { port } = await promise;
    const url = `ws://127.0.0.1:${port}/onebot/v11/ws`;
    const headers = { 'X-Self-ID': '10000', 'X-Client-Role': 'Universal' };
    const denied = new WebSocket(url, { headers: { ...headers, Authorization: 'Bearer wrong' } });
    const [error] = await once(denied, 'error');
    assert.match(error.message, /401/);
    const ws = new WebSocket(url, { headers: { ...headers, Authorization: `Bearer ${token}` } });
    await once(ws, 'open');
    const send = value => ws.send(JSON.stringify(value));
    const receive = async () => JSON.parse((await once(ws, 'message'))[0].toString());
    send({ post_type: 'message', message_type: 'private', user_id: 10001, message_id: 10001,
      message: [{ type: 'text', data: { text: 'hello' } }] });
    const context = await receive();
    assert.equal(context.action, 'bo.get_context');
    send({ echo: context.echo, retcode: 0, data: { session_id: 'mobile' } });
    const reply = await receive();
    assert.equal(reply.action, 'send_private_msg');
    assert.equal(reply.params.user_id, 10001);
    assert.equal(reply.params.message[0].data.text, 'reply: hello');
    send({ echo: reply.echo, retcode: 0 });
  } finally { stop(); }
});
