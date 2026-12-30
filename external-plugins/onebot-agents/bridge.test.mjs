import { EventEmitter, once } from 'node:events';
import assert from 'node:assert/strict';
import test from 'node:test';
import { connect } from './bridge.mjs';

test('routes an attachment and a single reply through the originating turn', async () => {
  const sent = new EventEmitter();
  const calls = [];
  let socket;
  class Peer extends EventEmitter {
    readyState = 1;
    constructor(url, options) {
      super();
      assert.equal(url.pathname, '/onebot/v11/ws');
      assert.equal(options.headers.Authorization, 'Bearer fixture-token-1234567890');
      socket = this;
    }
    send(frame, cb) {
      const call = JSON.parse(frame);
      calls.push(call);
      const data = {
        'bo.get_context': { session_id: 's1', attachment_count: 1 },
        'bo.get_attachment': { mime: 'image/png', data: 'YQ==' },
      }[call.action];
      cb();
      queueMicrotask(() => this.emit('message', JSON.stringify({ echo: call.echo, retcode: 0, data })));
      if (call.action === 'send_private_msg') setImmediate(() => sent.emit('reply'));
    }
    terminate() { this.emit('close'); }
  }
  const stop = connect(Peer, {
    url: 'ws://127.0.0.1:9271/onebot/v11/ws', token: 'fixture-token-1234567890',
    async respond({ context, text, attachment, progress, reply }) {
      assert.equal(context.session_id, 's1');
      assert.equal(text, 'hello');
      assert.deepEqual(await attachment(0), { mime: 'image/png', data: 'YQ==' });
      await progress('working');
      await reply('world');
    },
  });
  try {
    socket.emit('message', JSON.stringify({ post_type: 'message', message_type: 'private', user_id: 10002,
      message_id: 10002, message: [{ type: 'text', data: { text: 'hello' } }] }));
    await once(sent, 'reply', { signal: AbortSignal.timeout(2000) });
    assert.deepEqual(calls.map(call => call.action), ['bo.get_context', 'bo.get_attachment', 'bo.progress', 'send_private_msg']);
    assert.ok(calls.every(call => call.params.message_id === 10002));
    assert.equal(calls.at(-1).params.user_id, 10002);
  } finally { stop(); }
});
