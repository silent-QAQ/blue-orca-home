import { randomUUID, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer as httpServer } from 'node:http';
import { createServer as httpsServer } from 'node:https';

// Pass the server-side `ws` implementation: the browser API cannot set Authorization.
export function connect(WebSocket, { url, token, respond, onError = () => {}, WebSocketServer, listen }) {
  const target = listen ? null : new URL(url);
  if (target && (!['ws:', 'wss:'].includes(target.protocol) || target.username || target.password || target.search || target.hash ||
      (target.protocol === 'ws:' && target.hostname !== '127.0.0.1'))) {
    throw new Error('Use a loopback ws URL or an authenticated wss endpoint');
  }
  if (typeof token !== 'string' || !/^[A-Za-z0-9_-]{24,128}$/.test(token)) throw new Error('Invalid OneBot token');
  let socket, timer, closed = false;
  const pending = new Map();
  function call(action, params = {}) {
    if (socket?.readyState !== 1) return Promise.reject(new Error('OneBot offline'));
    const ws = socket;
    const echo = randomUUID();
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => settle(new Error('OneBot action timed out')), 10000);
      function settle(error, value) {
        if (!pending.delete(echo)) return;
        clearTimeout(timeout);
        if (error) reject(error); else resolve(value);
      }
      pending.set(echo, settle);
      try { ws.send(JSON.stringify({ action, params, echo }), error => { if (error) settle(error); }); }
      catch (error) { settle(error); }
    });
  }
  function open() {
    if (closed) return;
    attach(new WebSocket(target, { headers: { Authorization: `Bearer ${token}` }, maxPayload: 16 * 1024 * 1024, handshakeTimeout: 5000 }));
  }
  function attach(ws) {
    socket = ws;
    const lifecycle = new AbortController();
    const turns = new Map();
    ws.on('error', () => onError('OneBot connection failed'));
    ws.on('close', () => {
      lifecycle.abort();
      for (const settle of pending.values()) settle(new Error('OneBot disconnected'));
      socket = undefined;
      if (!closed && !listen) timer = setTimeout(open, 2000);
    });
    ws.on('message', async frame => {
      let event;
      try { event = JSON.parse(frame.toString()); } catch { return; }
      if (!event || typeof event !== 'object') return;
      if (pending.has(event.echo)) {
        pending.get(event.echo)(event.retcode === 0 ? null : new Error(`OneBot action failed (${event.retcode})`), event.data);
        return;
      }
      if (event.post_type === 'notice' && event.notice_type === 'bo.turn_closed') {
        turns.get(event.message_id)?.abort();
        return;
      }
      if (event.post_type !== 'message' || event.message_type !== 'private' ||
          !Number.isSafeInteger(event.message_id) || !Number.isSafeInteger(event.user_id)) return;
      const message_id = event.message_id;
      const turn = new AbortController();
      turns.set(message_id, turn);
      const signal = AbortSignal.any([turn.signal, lifecycle.signal, AbortSignal.timeout(165000)]);
      const scoped = (action, params) => {
        if (socket !== ws || lifecycle.signal.aborted) return Promise.reject(new Error('OneBot disconnected'));
        return call(action, { ...params, message_id });
      };
      let replied = false;
      async function reply(output) {
        signal.throwIfAborted();
        if (replied || typeof output !== 'string' || !output.trim()) throw new Error('Invalid or duplicate reply');
        await scoped('send_private_msg', { user_id: event.user_id, message: [{ type: 'text', data: { text: output } }] });
        replied = true;
      }
      try {
        const context = await scoped('bo.get_context');
        const text = event.message.filter(x => x.type === 'text').map(x => x.data.text).join('');
        const output = await respond({ context, text, signal, reply, eventId: randomUUID(),
          attachment: index => scoped('bo.get_attachment', { index }),
          progress: text => scoped('bo.progress', { text }),
        });
        if (!replied) await reply(output);
      } catch {
        if (!replied) await scoped('bo.fail').catch(() => {});
      } finally { turns.delete(message_id); }
    });
  }
  if (!listen) {
    open();
    return () => { closed = true; clearTimeout(timer); socket?.terminate(); };
  }
  const { host, port, tls, onListening } = listen;
  if (!tls && host !== '127.0.0.1') throw new Error('Public OneBot listeners require TLS');
  const server = tls ? httpsServer(tls) : httpServer();
  server.on('request', (_req, res) => res.writeHead(404).end());
  const incoming = new WebSocketServer({ noServer: true, maxPayload: 16 * 1024 * 1024 });
  const expected = Buffer.from(`Bearer ${token}`);
  server.on('upgrade', (request, stream, head) => {
    const auth = Buffer.from(request.headers.authorization ?? '');
    const allowed = request.url === '/onebot/v11/ws' && !request.headers.origin &&
      request.headersDistinct.authorization?.length === 1 && request.headers['x-client-role'] === 'Universal' &&
      /^\d+$/.test(request.headers['x-self-id'] ?? '') &&
      auth.length === expected.length && timingSafeEqual(auth, expected);
    if (!allowed || socket || closed) {
      stream.end(`HTTP/1.1 ${allowed ? '503 Service Unavailable' : '401 Unauthorized'}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
      return;
    }
    incoming.handleUpgrade(request, stream, head, attach);
  });
  server.on('error', error => onError(`OneBot listener failed (${error.code ?? 'unknown'})`));
  if (onListening) server.once('listening', () => onListening(server.address()));
  server.listen(port, host);
  return () => { closed = true; socket?.terminate(); incoming.close(); server.close(); };
}

export function transportOptions(env, WebSocketServer) {
  const mode = env.ORCA_TRANSPORT ?? 'forward';
  if (mode === 'forward') return { url: env.ORCA_URL ?? 'ws://127.0.0.1:9271/onebot/v11/ws' };
  if (mode !== 'reverse') throw new Error('ORCA_TRANSPORT must be forward or reverse');
  const port = Number(env.ORCA_LISTEN_PORT ?? '9271');
  const host = env.ORCA_LISTEN_HOST ?? '127.0.0.1';
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid ORCA_LISTEN_PORT');
  const { ORCA_TLS_CERT: cert, ORCA_TLS_KEY: key } = env;
  if (Boolean(cert) !== Boolean(key)) throw new Error('Set both ORCA_TLS_CERT and ORCA_TLS_KEY');
  return { WebSocketServer, listen: { host, port, tls: cert ? { cert: readFileSync(cert), key: readFileSync(key) } : undefined } };
}
