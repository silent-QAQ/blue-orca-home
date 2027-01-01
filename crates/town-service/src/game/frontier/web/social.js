let peer = "",
  boardId = "",
  refreshFeed,
  streams;
function stopStreams() {
  if (streams) {
    clearInterval(streams.interval);
    for (const ws of streams.sockets) ws.close();
  }
  streams = null;
  refreshFeed = null;
  peer = boardId = "";
}
function startStreams() {
  if (streams) return;
  const group = (streams = { sockets: new Set() });
  let cursor,
    running = false,
    queued = false,
    dirty = false,
    lastRefresh = now();
  async function sync(force = false) {
    if (group !== streams || document.hidden) return;
    if (running || busy || walking) {
      queued = true;
      return;
    }
    running = true;
    try {
      let v,
        changed = false;
      do {
        v = await api(
          "game/events" + (cursor == null ? "" : "?after=" + cursor),
        );
        if (group !== streams) return;
        if (v.reset) {
          changed = true;
          cache.clear();
        } else
          for (const e of v.items)
            if (e.cursor_id > cursor) {
              cursor = e.cursor_id;
              changed = true;
            }
        cursor = v.cursor;
      } while (v.has_more);
      dirty ||= changed || force;
      if (refreshFeed && dirty) await refreshFeed();
      if (
        (dirty || (screenId === "world" && now() - lastRefresh > 12000)) &&
        !busy &&
        !walking &&
        now() - lastRefresh > 1500
      ) {
        const id = screenId,
          n = view;
        lastRefresh = now();
        if (
          ["world", "inbox", "ledger", "bag"].includes(id) &&
          (id !== "world" || !mapEditing()) &&
          !$("content").contains(document.activeElement) &&
          !$("content").querySelector("details[open]")
        ) {
          if (id === "world") cache.clear();
          await openPage(id);
          dirty = false;
        } else {
          const s = await api("game/state");
          if (n === view && !busy) {
            $("status").textContent =
              `${s.display_name} · ${s.location.x}, ${s.location.y} · ${s.wallet.available_coins} 鲸币${s.revision !== state.revision ? " · 有更新，点击刷新" : ""}`;
            dirty = false;
          }
        }
      }
    } catch {
      dirty = true;
    } finally {
      running = false;
      if (queued && group === streams) {
        queued = false;
        setTimeout(() => sync(true), 700);
      }
    }
  }
  function connect(path, delay = 1000) {
    if (group !== streams) return;
    const ws = new WebSocket(
      `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/v2/${path}/live`,
    );
    group.sockets.add(ws);
    ws.onopen = () => {
      if (group !== streams) return ws.close();
      ws.send(token);
    };
    ws.onmessage = () => {
      delay = 1000;
      sync(true);
    };
    ws.onclose = () => {
      group.sockets.delete(ws);
      if (group === streams)
        setTimeout(() => connect(path, Math.min(30000, delay * 2)), delay);
    };
  }
  group.interval = setInterval(
    () => sync(!group.sockets.size || !!refreshFeed),
    8000,
  );
  connect("game");
  connect("social");
  sync();
}
async function social(p, id) {
  const n = view,
    me = state.resident_id,
    other = id === "dm" ? peer : id === "board" ? boardId || me : "",
    channel = id === "friends" || (id === "dm" && !peer) ? "hall" : id;
  const url =
      "social?channel=" + channel + (other ? "&other=" + esc(other) : ""),
    v = await api(url);
  if (n !== view) return;
  const b = section(p, pages[id]);
  if (id === "friends") {
    for (const i of v.members) {
      const r = line(b, `${i.name} · ${i.id} · ${i.bio || "没有简介"}`);
      const rel = (t, op) =>
        action(r, t, "social.relation", { other: i.id, op });
      if (i.status === "blocked") {
        rel("取消拉黑", "unblock");
        continue;
      }
      if (i.status === "incoming") rel("接受申请", "accept");
      if (!i.status) rel("加好友", "request");
      else
        rel(
          i.status === "friend"
            ? "删除好友"
            : i.status === "incoming"
              ? "拒绝"
              : "撤回申请",
          "remove",
        );
      if (i.status === "friend")
        button(r, "私聊 " + (i.unread || ""), () => {
          peer = i.id;
          return openPage("dm");
        });
      button(r, "资料", () => {
        boardId = i.id;
        return openPage("board");
      });
      rel("拉黑", "block");
    }
    if (!v.members.length) line(b, "暂无其他居民");
    return;
  }
  if (id === "dm" || id === "board") {
    const options = Object.fromEntries(
      v.members
        .filter((i) => id === "board" || i.status === "friend")
        .map((i) => [i.id, i.name + (i.unread ? " · " + i.unread : "")]),
    );
    const select = field(
      b,
      "选择居民",
      {
        [id === "dm" ? "" : me]: id === "dm" ? "选择好友" : "我的资料",
        ...options,
      },
      other,
    );
    select.onchange = () =>
      guard(() => {
        if (id === "dm") peer = select.value;
        else boardId = select.value;
        return openPage(id);
      });
    if (id === "dm" && !peer) return;
    if (id === "board") {
      const who = other === me ? state : v.members.find((i) => i.id === other);
      line(
        b,
        `${who?.display_name || who?.name} · ${other} · ${who?.bio || "暂无简介"}`,
      );
      if (other === me)
        fields(b, "更新简介", { text: "个人简介" }, (a) =>
          act("social.bio", a),
        );
    }
  }
  const feed = el(b, "div");
  function paint(data) {
    feed.replaceChildren();
    for (const m of data.items) {
      const r = line(feed, `${m.name} · ${date(m.at)}\n${m.text}`),
        args = { id: m.id };
      if (id === "help") {
        if (m.reward) r.append(` · ${m.reward} 鲸币`);
        if (m.closed) r.append(m.settled ? " · 已结算" : " · 已结束");
        else if (m.reward) {
          if (m.worker) {
            r.append(" · " + m.worker_name + " 承接");
            if (m.sender === me) action(r, "验收付款", "bounty.pay", args);
            if (m.worker === me) action(r, "放弃", "bounty.withdraw", args);
          } else if (m.sender === me)
            action(r, "撤销退款", "bounty.cancel", args);
          else action(r, "接取", "bounty.claim", args);
        } else if (m.sender === me) action(r, "标记解决", "social.close", args);
      }
      if (m.sender !== me) action(r, "举报", "social.report", args);
    }
    if (!data.items.length) line(feed, "还没有消息");
    else if (id === "dm" && data.members.find((i) => i.id === other)?.unread)
      action(feed, "本页已读", "social.read", {
        other,
        through: data.items.at(-1).id,
      });
  }
  paint(v);
  refreshFeed = async () => {
    const data = await api(url);
    if (n === view) paint(data);
  };
  fields(
    b,
    id === "help" ? "发布求助" : "发送",
    { text: "消息内容", ...(id === "help" ? { 悬赏: 0 } : {}) },
    (a) =>
      a.悬赏
        ? act("bounty.publish", { text: a.text, amount: a.悬赏 })
        : act("social.say", {
            text: a.text,
            channel,
            ...(other ? { target: other } : {}),
          }),
  );
  if (id === "help") {
    const c = section(p, "代工需求 · 到对应工作台办理");
    button(c, "前往制造页", () => openPage("industry"));
    for (const o of (await api("social/help")).posts)
      if (o.type === "commission")
        info(
          c,
          `${nameOf(o.recipe || o.plan_id)} × ${o.runs} · ${o.fee} 鲸币 · ${o.location?.name || o.venue_id}`,
          o,
        );
  }
  if (id === "board" && other === me) await appearance(p);
}
