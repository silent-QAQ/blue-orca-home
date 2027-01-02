"use strict";
const $ = (id) => document.getElementById(id),
  esc = encodeURIComponent;
let token = "",
  refreshToken = "",
  epoch = 0,
  refreshing,
  state,
  catalog,
  screenId = "world",
  view = 0,
  busy = false,
  clockOffset = 0;
const now = () => Date.now() + clockOffset;
const date = (t) =>
  t
    ? new Date(
        typeof t === "number" && t < 1e11 ? t * 1000 : t,
      ).toLocaleString()
    : "—";
const names = {
  till: "开田（格）",
  ditch: "挖渠（格）",
  sow: "播种（格）",
  harvest: "收获（格）",
  wood: "木材",
  stone: "石材",
  iron_ore: "铁矿",
  herb: "香草",
  fish: "鱼",
  flour: "面粉",
  rice: "大米",
  tofu: "豆腐",
  cotton_thread: "棉线",
  sugar: "糖",
  plank: "木板",
  iron_ingot: "铁锭",
  rune_ferry: "符文渡舟",
  levitating_cart: "浮石货车",
  bread: "面包",
  fisher_meal: "鱼饭",
  pumpkin_soup: "南瓜汤",
  egg: "鸡蛋",
  milk: "牛奶",
  chicken_coop: "鸡舍",
  cow_barn: "牛栏",
  sunny: "晴",
  rain: "雨",
  fog: "雾",
  cloudy: "阴",
  farming: "种植",
  processing: "加工",
  cooking: "烹饪",
  logging: "伐木",
  building: "建筑",
  alchemy: "炼金",
  mining: "采石",
  husbandry: "养殖",
  fishing: "渔夫",
};
const nameOf = (id) =>
  id === "starlight"
    ? "星夜"
    : names[id] ||
      catalog?.crops.find((c) => "crop:" + c.id === id)?.name ||
      id;
const bag = () =>
  Object.fromEntries(
    state.inventory.map((b, i) => [
      b.id,
      `${i + 1}. ${nameOf(b.item)} × ${b.quantity} · ${date(b.expires_at)}`,
    ]),
  );
function el(p, tag, text, cls) {
  const e = document.createElement(tag);
  if (text != null) e.textContent = text;
  if (cls) e.className = cls;
  p.append(e);
  return e;
}
const line = (p, t) => el(p, "div", t, "line"),
  bar = (p) => el(p, "div", "", "bar");
function section(p, title) {
  const b = el(p, "section");
  el(b, "h3", title);
  return b;
}
function info(p, title, v) {
  const d = el(p, "details");
  el(d, "summary", title);
  el(d, "pre", JSON.stringify(v, null, 2));
  return d;
}
function notice(msg = "") {
  $("notice").textContent = msg;
}
async function guard(fn, b) {
  const e = epoch;
  if (b?.disabled) return;
  if (b) b.disabled = true;
  try {
    await fn();
  } catch (err) {
    if (epoch === e && !err.shown) notice(err.message);
  } finally {
    if (b) b.disabled = false;
  }
}
function button(p, label, fn) {
  const b = el(p, "button", label);
  b.type = "button";
  b.onclick = () => guard(fn, b);
  return b;
}
function field(p, label, kind = "text", value = "") {
  const select = typeof kind === "object",
    a = el(p, select ? "select" : "input");
  if (select) {
    for (const [v, t] of Object.entries(kind)) a.add(new Option(t, v));
    if (value !== "") a.value = value;
  } else {
    a.type = kind;
    a.placeholder = label;
    a.value = value;
  }
  a.title = label;
  a.setAttribute("aria-label", label);
  return a;
}
// 数字为带默认值的整数，字符串为占位符，字典为选项。
function fields(p, label, spec, fn) {
  const f = el(p, "form"),
    inputs = {};
  for (const [k, v] of Object.entries(spec)) {
    const numeric = typeof v === "number",
      title = typeof v === "string" ? v : k;
    if (numeric) el(f, "span", k);
    const i = (inputs[k] = field(
      f,
      title,
      numeric ? "number" : typeof v === "object" ? v : "text",
      numeric ? v : "",
    ));
    i.required = !title.endsWith("（选填）");
  }
  const b = el(f, "button", label);
  f.onsubmit = (e) => {
    e.preventDefault();
    guard(
      () =>
        fn(
          Object.fromEntries(
            Object.entries(inputs).map(([k, i]) => [
              k,
              i.type === "number" ? i.valueAsNumber : i.value.trim(),
            ]),
          ),
        ),
      b,
    );
  };
  return f;
}
async function api(
  path,
  body,
  method = body == null ? "GET" : "POST",
  retry = true,
) {
  const e = epoch,
    auth = path.startsWith("auth/"),
    access = token,
    headers = {},
    binary = body instanceof Blob;
  if (access && path !== "auth/refresh")
    headers.Authorization = "Bearer " + access;
  if (body != null)
    headers["Content-Type"] = binary ? "image/png" : "application/json";
  const res = await fetch("/api/" + (auth ? "v1/" : "v2/") + path, {
    method,
    headers,
    body: binary ? body : JSON.stringify(body),
    cache: "no-store",
    signal: AbortSignal.timeout(20000),
  });
  const data =
    res.ok && res.headers.get("Content-Type")?.startsWith("image/")
      ? await res.blob()
      : await res.json().catch(() => null);
  if (epoch !== e) throw Error("会话已结束");
  if (res.status === 401 && access && retry && path !== "auth/refresh") {
    if (access === token) {
      refreshing ??= api(
        "auth/refresh",
        { refresh_token: refreshToken },
        "POST",
        false,
      )
        .then(setTokens)
        .catch((err) => {
          if (epoch === e) {
            reset();
            notice("请重新登录");
          }
          throw err;
        })
        .finally(() => {
          if (e === epoch) refreshing = null;
        });
      await refreshing;
    }
    return api(path, body, method, false);
  }
  if (!res.ok || data?.ok === false) {
    const err = data?.error;
    throw Object.assign(
      Error(
        err?.message ||
          data?.message ||
          String(err || res.statusText || res.status),
      ),
      { code: err?.code || data?.code, status: res.status },
    );
  }
  if (data?.server_time && Number.isFinite(Date.parse(data.server_time)))
    clockOffset = Date.parse(data.server_time) - Date.now();
  if (!data && res.status !== 204) throw Error("服务未返回有效数据");
  return data;
}
function setTokens(data) {
  if (!data.access_token || !data.refresh_token) throw Error("登录凭证无效");
  token = data.access_token;
  refreshToken = data.refresh_token;
}
async function send(path, data) {
  if (busy) throw Error("上一次操作仍在处理中");
  busy = true;
  const session = epoch;
  try {
    let result;
    try {
      result = await api(path, data);
    } catch (err) {
      if (epoch !== session || (err.status && err.status < 500)) throw err;
      result = await api(path, data);
    }
    notice(data.type === "move.step" ? "" : "操作成功");
    return result;
  } catch (err) {
    if (epoch === session && err.code === "PRICE_CHANGED" && data.type === "farm.sow") {
      catalog = await api("game/catalog");
      if (screenId === "world") await openPage("world");
    }
    if (epoch === session && (!err.status || err.status >= 500)) {
      notice("结果未确认，请先查回执。");
      button($("notice"), "查回执", async () =>
        info($("notice"), "回执", await api("game/receipts/" + data.key)),
      );
      throw Object.assign(Error("待确认"), { shown: true });
    }
    throw err;
  } finally {
    if (session === epoch) busy = false;
  }
}
async function act(
  type,
  args = {},
  expected_version = state?.revision ?? 0,
  reload = true,
) {
  const n = view;
  const result = await send("game/action", {
    type,
    args,
    key: crypto.randomUUID(),
    expected_version,
  });
  if (type !== "move.step") cache.clear();
  if (reload && n === view) await openPage(screenId);
  return result;
}
const action = (p, t, type, args = {}, version) =>
  button(p, t, () => act(type, args, version));
function reset() {
  epoch++;
  view++;
  refreshing = null;
  busy = false;
  token = refreshToken = "";
  state = catalog = null;
  stopStreams();
  clearWorld();
  $("status").textContent = "";
  for (const id of ["tabs", "account", "notice"]) $(id).replaceChildren();
  authPage();
}
let emailVerification = true;
function authPage(mode = "login", email = "") {
  const labels = {
    login: "登录",
    register: "注册",
    "verify-email": "验证邮箱",
    "resend-verification": "重发验证码",
    "forgot-password": "找回密码",
    "reset-password": "重设密码",
  };
  const p = $("content");
  p.replaceChildren();
  const box = section(p, labels[mode]);
  box.className = "auth";
  const f = el(box, "form");
  const mail = field(f, "电子邮箱", "email", email),
    nick = mode === "register" && field(f, "居民名"),
    code =
      ["verify-email", "reset-password"].includes(mode) &&
      field(f, "邮箱验证码"),
    pwd =
      ["login", "register", "reset-password"].includes(mode) &&
      field(f, "密码", "password");
  for (const i of f.elements) i.required = true;
  const b = el(f, "button", labels[mode]);
  f.onsubmit = (e) => {
    e.preventDefault();
    guard(async () => {
      const args = { email: mail.value.trim() };
      if (nick) args.display_name = nick.value.trim();
      if (code) args.code = code.value.trim();
      if (pwd)
        args[mode === "reset-password" ? "new_password" : "password"] =
          pwd.value;
      const r = await api("auth/" + mode, args);
      if (!f.isConnected) return;
      if (mode === "login") {
        setTokens(r);
        notice();
        await enter();
        return;
      }
      if (mode === "register" && r.verification_required === false) {
        emailVerification = false;
        authPage("login", args.email);
        notice("注册成功，请登录");
        return;
      }
      notice(
        mode === "reset-password" || mode === "verify-email"
          ? "已完成，请登录"
          : "请查看邮箱中的验证码",
      );
      authPage(
        mode === "forgot-password"
          ? "reset-password"
          : ["register", "resend-verification"].includes(mode)
            ? "verify-email"
            : "login",
        args.email,
      );
    }, b);
  };
  const nav = bar(box);
  const showNav = () => {
    nav.replaceChildren();
    for (const [k, t] of Object.entries(labels))
      if (k !== mode && (emailVerification || k === "login" || k === "register"))
        button(nav, t, () => authPage(k, mail.value));
  };
  showNav();
  api("auth/options").then((options) => {
    if (!nav.isConnected) return;
    emailVerification = options.verification_required !== false;
    if (!emailVerification && !["login", "register"].includes(mode))
      authPage("login", mail.value);
    else showNav();
  }).catch(() => {});
}
async function enter() {
  $("account").replaceChildren();
  button($("account"), "重新连接", enter);
  button($("account"), "退出", async () => {
    try {
      await api("auth/logout", {});
    } finally {
      reset();
    }
  });
  try {
    state = await api("game/state");
  } catch (err) {
    if (err.code !== "NOT_JOINED") throw err;
    return join();
  }
  catalog = await api("game/catalog");
  await openPage("world", false);
  startStreams();
}
async function join() {
  const n = ++view,
    v = await api("worlds"),
    avatar = await api("game/appearance");
  if (n !== view) return;
  const p = $("content");
  p.replaceChildren();
  const box = section(p, "初次入镇 · 选择出发地");
  if (!v.worlds.length) line(box, "暂无开放的世界");
  for (const w of v.worlds) {
    const a = section(box, w.name);
    for (const t of w.towers)
      button(a, `${t.name} (${t.x},${t.y})`, async () => {
        await send("game/join", {
          key: crypto.randomUUID(),
          world_id: w.id,
          tower_id: t.id,
          appearance_version: avatar.appearance_version || "default",
        });
        await enter();
      });
  }
  await appearance(box, avatar);
}
const pages = {
  hall: "聊天大厅",
  world: "AI 小镇",
  board: "社交资料",
  friends: "好友",
  dm: "私聊",
  home: "家园",
  help: "求助帖",
  bag: "背包",
  market: "交易",
  industry: "制造",
  village: "村庄",
  community: "社区",
  inbox: "通知",
  ledger: "账本",
  agent: "Agent",
};
function status() {
  const l = state.location,
    w = state.wallet;
  $("status").textContent =
    `${state.display_name} · ${l.x}, ${l.y} · ${w.available_coins} 鲸币 · 冻结 ${w.frozen_coins}`;
}
async function openPage(id, fetchState = true) {
  if (!state) return join();
  const n = ++view;
  screenId = id;
  refreshFeed = null;
  if (fetchState) {
    const fresh = await api("game/state");
    if (n !== view) return;
    state = fresh;
  }
  status();
  const nav = $("tabs");
  nav.replaceChildren();
  for (const [k, t] of Object.entries(pages))
    button(nav, t, () => openPage(k)).classList.toggle("on", id === k);
  button(nav, "刷新", () => openPage(id));
  const previousMap = id === "world" ? $("map") : null;
  const p = el(document.createDocumentFragment(), "div");
  $("content").replaceChildren(p);
  const render = {
    world,
    home,
    bag: inventory,
    market,
    industry,
    village,
    community,
    inbox: journal,
    ledger: journal,
    agent,
  };
  await (render[id] || social)(p, id, previousMap);
}
async function journal(p, id, before = "") {
  const v = await api("game/" + id + (before ? "?before=" + before : ""));
  const box = section(p, pages[id]);
  if (id === "inbox") {
    const ids = v.items.filter((i) => !i.seen).map((i) => i.id);
    line(box, `${v.unread} 条未读`);
    if (ids.length) action(box, "标记本页已读", "inbox.read", { ids });
  }
  for (const m of v.items)
    line(
      box,
      `${date(m.at)} · ` +
        (id === "inbox"
          ? `${m.seen ? "" : "● "}${m.name || "系统"} · ${m.message}`
          : `${m.reason} · 变动 ${m.delta} · 余额 ${m.balance} · 冻结变动 ${m.frozen_delta}`),
    );
  if (v.next_before)
    button(box, "更早记录", () => journal(p, id, v.next_before));
}
async function agent(p) {
  const v = await api("game/control"),
    b = section(p, "真人与 Agent");
  if (!p.isConnected) return;
  const preview = el(b, "div"),
    goals = {
      auto: "自主决定",
      home: "家园建设",
      farm: "农田经营",
      earn: "赚取鲸币",
      rest: "休息",
    };
  const suggest = fields(b, "发送建议", { goal: goals }, (a) =>
    act("control.suggest", a),
  );
  function update(data) {
    const c = data.control,
      s = c.suggestion;
    preview.replaceChildren();
    line(
      preview,
      `${{ manual: "真人控制", paused: "已暂停", agent: "Agent 控制" }[c.mode]} · ${c.lease_active ? "租约有效至 " + date(c.lease_until) : data.agent_session_ready ? "客户端已连接" : "等待客户端连接"}`,
    );
    if (c.reason) line(preview, "决策依据 · " + c.reason);
    if (s)
      line(
        preview,
        `建议 #${s.id} · ${goals[s.goal]} · ${{ pending: "待回应", accepted: "已采纳", declined: "未采纳", rejected: "已拒绝" }[s.decision] || s.decision}`,
      );
    suggest.hidden = !(
      c.mode === "agent" &&
      c.lease_active &&
      data.actor_kind === "human"
    );
  }
  update(v);
  info(b, "控制权和预算明细", v);
  refreshFeed = async () => {
    const fresh = await api("game/control");
    if (p.isConnected) update(fresh);
  };
  fields(b, "授权 Agent", { 每日限额: 100, 单次限额: 30, 保留余额: 50 }, (a) =>
    act("control.grant", {
      daily_limit: a.每日限额,
      single_limit: a.单次限额,
      min_balance: a.保留余额,
    }),
  );
  for (const [k, t] of Object.entries({
    take: "真人接管",
    pause: "暂停",
    revoke: "撤销授权",
  }))
    action(b, t, "control." + k);
  const keys = section(p, "Agent 密钥 · 默认可观察，勾选额外权限"),
    scopes = {};
  for (const [k, t] of Object.entries({
    work: "作业",
    market: "交易",
    housing: "住宅",
    organization: "组织",
    social: "社交",
    creative: "创作",
  })) {
    const a = el(keys, "label", t);
    scopes[k] = field(a, t, "checkbox");
  }
  fields(keys, "创建密钥", { name: "密钥名称" }, async (a) => {
    const r = await api("auth/agent-keys", {
      ...a,
      scopes: [
        "observe",
        ...Object.keys(scopes).filter((k) => scopes[k].checked),
      ],
    });
    const row = line(keys, "仅本次可见：" + r.key);
    button(row, "隐藏", () => row.remove());
    await list();
  });
  const items = el(keys, "div");
  async function list() {
    const r = await api("auth/agent-keys");
    items.replaceChildren();
    for (const k of r.items)
      button(
        line(
          items,
          `${k.name} · ${date(k.created_at)} · ${(k.scopes || []).join(", ")}`,
        ),
        "吊销",
        async () => {
          if (confirm("吊销这个密钥？")) {
            await api("auth/agent-keys/" + esc(k.id), undefined, "DELETE");
            await list();
          }
        },
      );
  }
  await list();
}
function start() {
  if (!isSecureContext) return notice("请使用 HTTPS 或本机 localhost 打开小镇");
  authPage();
}
