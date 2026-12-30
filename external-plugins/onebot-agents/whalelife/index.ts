import type { Context } from 'whalelife';
import WebSocket, { WebSocketServer } from 'ws';
import { connect, transportOptions } from './bridge.mjs';

export async function apply(ctx: Context) {
  const cfg = await ctx.config.read();
  const token = process.env.ORCA_TOKEN;
  if (!token) throw new Error('Set ORCA_TOKEN before starting WhaleLife');
  const channel = ctx.channels.register({
    id: 'orca', account: 'local', permission: 'off',
    ...(typeof cfg.persona === 'string' && cfg.persona ? { persona: cfg.persona } : {}),
    // receive() records delivery only after the OneBot action is acknowledged.
    async send(message) {
      const turn = turns.get(message.peer);
      if (!turn || turn.signal.aborted) throw new Error('No active Orca reply');
      await turn.reply(message.text);
    },
  });
  const turns = new Map<string, { signal: AbortSignal; reply: (text: string) => Promise<void> }>();
  ctx.effect(() => {
    const close = connect(WebSocket, {
      ...transportOptions(process.env, WebSocketServer), token,
      onError: (error: string) => ctx.logger.warn(error),
      async respond({ context, text, signal, progress, eventId, reply }: {
        context: { session_id: string; attachment_count: number }; text: string; signal: AbortSignal;
        progress: (text: string) => Promise<unknown>; eventId: string; reply: (text: string) => Promise<void>;
      }) {
        if (context.attachment_count) throw new Error('This WhaleLife adapter accepts text only');
        const peer = context.session_id;
        if (turns.has(peer)) throw new Error('This session is busy');
        turns.set(peer, { signal, reply });
        try {
          await progress('正在等待 WhaleLife 回复…').catch(() => {});
          const result = await channel.receive({ peer, sender: 'orca-user', messageId: eventId, text }, { signal });
          if (result.status !== 'sent') throw new Error('WhaleLife returned no reply');
        } finally { turns.delete(peer); }
      },
    });
    return () => { close(); channel.dispose(); };
  });
}
