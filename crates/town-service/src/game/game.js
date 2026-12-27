"use strict";
const desktop = location.pathname === "/town" && window.parent !== window;
const $ = (id) => document.getElementById(id),
  canvas = $("map"),
  ctx = canvas.getContext("2d"),
  notice = (t) => ($("hint").textContent = t);
const palette = [
  "#9cbd6b",
  "#eed199",
  "#b69968",
  "#70bcca",
  "#498ba8",
  "#d9bf8e",
  "#7da262",
  "#69a1a9",
];
const inks = [
  "#ede5d1",
  "#fff9e7",
  "#243942",
  "#936748",
  "#d79456",
  "#efbc86",
  "#e96d64",
  "#a5484d",
  "#efaac4",
  "#f6cf51",
  "#9bc96f",
  "#438561",
  "#359491",
  "#7dc7dd",
  "#4f77ac",
  "#91618f",
];
const tabs = {
  town: "AI 小镇",
  hall: "聊天大厅",
  board: "社交资料",
  friends: "好友",
  dm: "私聊",
  home: "家园",
  help: "求助帖",
};
let token = "",
  refreshToken = "",
  renewal = null,
  s = null,
  page = "town",
  peer = "",
  selected,
  stamp = 0,
  seq = 0,
  epoch = 0,
  writing = false,
  ws,
  feedId = 0,
  design,
  history = [],
  ink = 3;
const chunks = new Map();
function button(parent, t, fn) {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = t;
  b.onclick = fn;
  parent.append(b);
  return b;
}
function line(parent, t) {
  const el = document.createElement("article");
  el.textContent = t;
  parent.append(el);
  return el;
}
function exit() {
  closeKeys();
  epoch++;
  seq++;
  feedId++;
  token = "";
  refreshToken = "";
  renewal = null;
  s = null;
  ws?.close();
  chunks.clear();
  $("play").hidden = $("exit").hidden = true;
  $("entry").hidden = false;
  $("wallet").textContent = "";
  $("secret").value = $("body").value = "";
  $("attachment").value = "";
  $("messages").replaceChildren();
  $("profile").replaceChildren();
  peer = "";
  design = null;
  history = [];
  $("inbox").replaceChildren();
  $("who").replaceChildren();
  $("news").open = false;
  $("amount").value = "";
  $("tabs").querySelector("[data-key=dm]").textContent = "私聊";
  paint.clearRect(0, 0, 512, 512);
  ctx.clearRect(0, 0, 960, 540);
  notice("已退出小镇");
}
async function renewToken(session) {
  if (!refreshToken) return false;
  const res = await fetch("/api/v1/auth/refresh", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ refresh_token: refreshToken }),
    cache: "no-store",
    signal: AbortSignal.timeout(10000),
  });
  const v = await res.json().catch(() => ({}));
  if (session !== epoch) return false;
  if (res.status === 401) {
    refreshToken = "";
    return false;
  }
  if (!res.ok || !v.access_token || !v.refresh_token)
    throw Error("暂时无法续期，请稍后重试");
  token = v.access_token;
  refreshToken = v.refresh_token;
  return true;
}
async function api(path, data, auth = true, retry = true, method = data ? "POST" : "GET") {
  if (desktop) {
    return window.parent.townCall("/api/v1/" + path, data);
  }
  const sent = token;
  const headers = {};
  if (auth) headers.Authorization = "Bearer " + token;
  const binary = data instanceof Blob;
  if (data) headers["Content-Type"] = binary ? "application/octet-stream" : "application/json";
  const session = epoch;
  const res = await fetch("/api/v1/" + path, {
    method,
    headers,
    body: binary ? data : data ? JSON.stringify(data) : undefined,
    cache: "no-store",
    signal: AbortSignal.timeout(20000),
  });
  const v = res.ok && !data && path.startsWith("files/") ? await res.blob()
    : res.status === 204 ? {} : await res.json().catch(() => ({}));
  if (session !== epoch) throw Error("登录状态已变化");
  if (
    !res.ok &&
    auth &&
    retry &&
    res.status === 401 &&
    refreshToken &&
    path !== "auth/refresh"
  ) {
    if (sent === token) {
      renewal ??= renewToken(session).finally(() => {
        if (session === epoch) renewal = null;
      });
      await renewal;
    }
    if (session !== epoch) throw Error("登录状态已变化");
    if (sent !== token) return api(path, data, auth, false, method);
  }
  if (!res.ok) {
    if (auth && res.status === 401) exit();
    throw Error(v.message || "操作失败，状态码 " + res.status);
  }
  return v;
}
$("exit").onclick = async () => {
  try {
    await api("auth/logout", {});
  } catch {
    exit();
    notice("已在本页退出，未能确认服务器注销");
    return;
  }
  exit();
};
$("mode").onchange = () => {
  const m = $("mode").value;
  const emailOnly = m === "resend-verification" || m === "forgot-password";
  $("authSubmit").textContent = {
    register: "注册", "verify-email": "验证邮箱", "resend-verification": "重发验证邮件",
    "forgot-password": "发送重置邮件", "reset-password": "重置密码"
  }[m] || "进入小镇";
  $("secret").hidden = emailOnly;
  $("secret").required = !emailOnly;
  $("newPassword").hidden = m !== "reset-password";
  $("newPassword").required = m === "reset-password";
  $("newPassword").value = "";
  $("name").required = m === "register";
  $("name").hidden = m !== "register";
  $("email").hidden = m === "token";
  $("email").required = m !== "token";
  $("secret").value = "";
  $("secret").placeholder =
    m === "token"
      ? "登录令牌"
      : m === "verify-email" || m === "reset-password"
        ? "邮箱验证码"
        : "密码（至少 8 位）";
  $("secret").autocomplete =
    m === "login"
      ? "current-password"
      : m === "register"
        ? "new-password"
        : "off";
};
$("auth").onsubmit = async (e) => {
  e.preventDefault();
  if (!window.isSecureContext) {
    notice("请通过 HTTPS 或本机地址访问");
    return;
  }
  const b = e.submitter;
  b.disabled = true;
  $("mode").disabled = true;
  try {
    const m = $("mode").value,
      email = $("email").value.trim(),
      password = $("secret").value;
    notice("正在连接…");
    if (m === "resend-verification" || m === "forgot-password" || m === "reset-password") {
      const reset = m === "reset-password";
      await api("auth/" + m, reset
        ? { email, code: password.trim(), new_password: $("newPassword").value }
        : { email }, false);
      $("mode").value = reset ? "login" : m === "forgot-password" ? "reset-password" : "verify-email";
      $("mode").onchange();
      notice(reset ? "密码已重置，请重新登录。" : "如邮箱符合条件，请查收验证码。");
      return;
    }
    if (m === "register" || m === "verify-email") {
      await api(
        "auth/" + m,
        m === "register"
          ? { email, password, display_name: $("name").value }
          : { email, code: password.trim() },
        false,
      );
      $("mode").value = m === "register" ? "verify-email" : "login";
      $("mode").onchange();
      notice(
        m === "register" ? "请查收邮件，输入验证码。" : "验证成功，请登录。",
      );
      return;
    }
    if (!token) {
      if (m === "token") {
        token = password.trim();
        refreshToken = "";
      } else {
        const logged = await api("auth/login", { email, password }, false);
        token = logged.access_token;
        refreshToken = logged.refresh_token || "";
      }
    }
    $("secret").value = "";
    startGame(await api("game/join", {}));
    if (!desktop) connect(epoch);
  } catch (err) {
    token = "";
    notice(err.message);
  } finally {
    b.disabled = false;
    $("mode").disabled = false;
  }
};
function startGame(state) {
  s = state;
  stamp = performance.now();
  $("entry").hidden = true;
  $("play").hidden = false;
  $("exit").hidden = desktop;
  notice("欢迎回来，" + s.name + "！");
  selected = [s.x, s.y];
  const tab = location.hash.slice(1);
  show(Object.hasOwn(tabs, tab) ? tab : "town");
  update();
}
function connect(n) {
  if (!s || epoch !== n) return;
  ws = new WebSocket(
    (location.protocol === "https:" ? "wss://" : "ws://") +
      location.host +
      "/api/v1/live",
  );
  ws.onopen = () => {
    if (n === epoch) ws.send(token);
  };
  ws.onmessage = () => {
    if (n === epoch) feed();
  };
  ws.onclose = () => {
    if (n === epoch) setTimeout(() => connect(n), 4000);
  };
}
for (const [k, t] of Object.entries(tabs))
  button($("tabs"), t, () => show(k)).dataset.key = k;
function show(k) {
  if (page !== k) {
    closeKeys();
    $("attachment").value = "";
    $("body").value = "";
    $("amount").value = "";
    $("messages").replaceChildren();
    $("profile").replaceChildren();
    $("compose").hidden = true;
    $("who").hidden = true;
  }
  page = k;
  for (const b of $("tabs").children)
    b.classList.toggle("on", b.dataset.key === k);
  for (const v of ["town", "home", "social"])
    $(v).hidden = v !== (k === "town" || k === "home" ? k : "social");
  peer = k === "board" ? s.id : "";
  if (k === "home") loadHome();
  else if (k === "town") draw();
  else feed();
}
async function refresh() {
  const n = ++seq;
  try {
    const v = await api("game/state");
    if (n !== seq) return;
    s = v;
    stamp = performance.now();
    update();
  } catch (e) {
    notice(e.message);
  }
}
async function act(action) {
  if (writing || !s) return false;
  writing = true;
  seq++;
  notice("");
  const session = epoch;
  const key = crypto.randomUUID();
  try {
    let r;
    try {
      r = await api("game/action", { key, ...action });
    } catch (err) {
      if (
        session !== epoch ||
        !s ||
        !(err instanceof TypeError || err.name === "TimeoutError")
      )
        throw err;
      r = await api("game/action", { key, ...action });
    }
    if (action.type === "step") {
      s.x = r.x;
      s.y = r.y;
      selected = [s.x, s.y];
      draw();
      timer();
    } else {
      await refresh();
      await feed();
      notice(
        "已完成" +
          (r.delta ? " · " + (r.delta > 0 ? "+" : "") + r.delta + " 鲸币" : ""),
      );
    }
    return true;
  } catch (e) {
    notice(e.message);
    return false;
  } finally {
    writing = false;
  }
}
const now = () => s.now + Math.floor((performance.now() - stamp) / 1000);
function update() {
  if (!s) return;
  const news = s.inbox || [];
  $("tabs").querySelector("[data-key=dm]").textContent = s.unread
    ? `私聊 (${s.unread})`
    : "私聊";
  $("news").hidden = !news.length;
  $("newsTitle").textContent = `小镇通知 · ${news.length} 条未读`;
  $("inbox").replaceChildren();
  for (const m of news)
    line(
      $("inbox"),
      m.actor + " " + m.message + (m.subject ? " #" + m.subject : ""),
    );
  if (news.length)
    button($("inbox"), "标为已读", () =>
      act({ type: "acknowledge", through: news.at(-1).id }),
    );
  $("wallet").textContent = `${s.name} · ${s.coins} 鲸币`;
  const chosen = $("crop").value || "1";
  $("crop").replaceChildren(
    ...s.crops.map(
      (c) =>
        new Option(
          `${c.name} · ${c.wet ? "水田" : "旱田"} · ${c.seed} 币 / ${c.seconds} 秒 · 售 ${c.price * c.multiplier}`,
          c.id,
        ),
    ),
  );
  $("crop").value = chosen;
  $("dry").textContent = `开旱田 −${s.economy.dry}`;
  $("wet").textContent = `开水田 −${s.economy.wet}`;
  $("specials").textContent =
    "今日双倍：" +
    s.crops
      .filter((c) => c.multiplier === 2)
      .map((c) => c.name)
      .join("、") +
    ` · 已售 ${s.farm.income}/${s.economy.daily_cap} 鲸币`;
  $("ledger").replaceChildren();
  for (const l of s.ledger || [])
    line(
      $("ledger"),
      `${l.reason}  ${l.delta > 0 ? "+" : ""}${l.delta} · 余额 ${l.balance}`,
    );
  $("bag").textContent = "仓库 " + s.farm.bag.length + "/100";
  for (const b of s.farm.bag) {
    const c = s.crops[b.crop];
    button(
      $("bag"),
      `出售${c.name} +${c.price * c.multiplier} · ${new Date(b.expires * 1000).toLocaleTimeString()} 到期`,
      () => act({ type: "sell", batch: b.id }),
    );
  }
  timer();
  draw();
}
$("land").onchange = timer;
$("change").onclick = async () => {
  const [x, y] = selected;
  if (await act({ type: "landscape", x, y, tile: +$("land").value })) {
    chunks.clear();
    draw();
  }
};
function timer() {
  if (!s || page !== "town") return;
  const [x, y] = selected,
    f = s.farm.fields[selected],
    p = f?.plant,
    remaining = p ? p.ready - now() : 0;
  const own = x >= s.ox && x < s.ox + 16 && y >= s.oy && y < s.oy + 16;
  $("cell").textContent =
    `${x}, ${y} · ${!own ? "地皮外" : !f ? "草地" : f.wet ? "水田" : "旱田"} ${p ? s.crops[p.crop].name + (remaining > 0 ? " · " + remaining + " 秒后成熟" : " · 可收获") : ""} · 已开垦 ${Object.keys(s.farm.fields).length}/8 · 地皮起点 ${s.ox}, ${s.oy}`;
  $("dry").disabled = $("wet").disabled = !!f || !own;
  const current = s.terrain?.[selected] || 0;
  const cost = s.costs[[current, $("land").value]];
  $("change").disabled = !own || !!f || cost == null;
  $("change").textContent = cost == null ? "无需改造" : `改造 −${cost} 鲸币`;
  if (current) {
    $("dry").disabled = $("wet").disabled = true;
    $("cell").textContent = $("cell").textContent.replace(
      "草地",
      { 1: "沙地", 2: "泥土", 5: "石板路", 7: "浅沟渠" }[current],
    );
  }
  $("sow").disabled = !f || !!p;
  $("harvest").disabled = !p || remaining > 0;
}
for (const a of ["dry", "wet", "sow", "harvest"])
  $(a).onclick = () => {
    const [x, y] = selected;
    act({
      x,
      y,
      ...(a === "sow"
        ? { type: a, crop: +$("crop").value }
        : a === "harvest"
          ? { type: a }
          : { type: "till", wet: a === "wet" }),
    });
  };
const directions = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
  a: [-1, 0],
  d: [1, 0],
  w: [0, -1],
  s: [0, 1],
};
let moved = -1000;
function step([dx, dy]) {
  if (page !== "town" || !s || writing || performance.now() - moved < 700)
    return;
  moved = performance.now();
  act(s.room?{type:"community",task:{op:"walk",dx,dy}}:{ type: "step", dx, dy });
}
addEventListener("keydown", (e) => {
  if (
    !s ||
    page !== "town" ||
    e.ctrlKey ||
    e.metaKey ||
    e.altKey ||
    e.target.matches("input,select,textarea")
  )
    return;
  const d = directions[e.key];
  if (Array.isArray(d)) {
    e.preventDefault();
    step(d);
  }
});
for (const b of $("pad").querySelectorAll("button"))
  b.onclick = () => step(b.dataset.d.split(",").map(Number));
function camera() {
  return [
    Math.max(0, Math.min(9940, s.x - 30)),
    Math.max(0, Math.min(9968, s.y - 16)),
  ];
}
canvas.onclick = (e) => {
  const [a, b] = camera(),
    r = canvas.getBoundingClientRect(),
    x = a + Math.floor(((e.clientX - r.left) * 60) / r.width),
    y = b + Math.floor((((e.clientY - r.top) * 540) / r.height - 28) / 16);
  if (Math.abs(s.x - x) + Math.abs(s.y - y) > 1) {
    notice("请先走到目标旁边");
    return;
  }
  selected = [x, y];
  timer();
  draw();
};
function loadTile(x, y) {
  const id = `${s.world}/chunks/${x}/${y}`;
  let ch = chunks.get(id);
  if (!ch) {
    if (chunks.size >= 12) chunks.delete(chunks.keys().next().value);
    const n = epoch;
    chunks.set(id, true);
    api("worlds/" + id, undefined, false)
      .then((v) => {
        if (n !== epoch) return;
        v.deco = new Map(v.decorations.map((d) => [d.y * 10000 + d.x, d.kind]));
        chunks.set(id, v);
        draw();
      })
      .catch(() => {
        chunks.delete(id);
        if (n === epoch) setTimeout(draw, 1300);
      });
  }
  return ch?.tiles ? ch : null;
}
function rect(color, x, y, w, h) {
  ctx.fillStyle = color;
  ctx.fillRect(x, y, w, h);
}
function ground(t, i, j, x, y) {
  // World-space variation is stable while panning across chunk boundaries.
  let h = Math.imul(i + 37, 374761393) ^ Math.imul(j + 11, 668265263);
  h = Math.imul(h ^ (h >>> 13), 1274126177) >>> 0;
  const u = x + 2 + (h % 9), v = y + 4 + ((h >>> 8) % 9);
  rect(palette[t], x, y, 16, 16);
  if (t === 5) {
    rect("#b3936938", x, y, 16, 1);
    rect("#fff5c746", x, y+1, 16, 1);
    rect("#a7845b42", x + (j%2 ? 8 : 0), y+1, 1, 15);
    if (h%3) rect("#f8dea1", u, v, 3, 1);
  } else if (t === 3 || t === 4 || t === 7) {
    if (h%4) {
      rect("#eefcfe99", u-1, v, 5, 1);
      rect("#eefcfe70", u+3, v-1, 2, 1);
      rect("#15506840", u, v+2, 4, 1);
    }
  } else if (t === 0 || t === 6) {
    if (h%5 === 0) {
      rect("#436e3b55", u, v, 4, 1);
      rect("#518c42aa", u, v-2, 1, 2);
      rect("#518c42aa", u+3, v-1, 1, 1);
      rect("#dae993", u+1, v-3, 1, 3);
    } else if (h%3 === 1) {
      rect("#c1d976", u, v, 2, 1);
      rect("#60854155", u-1, v+1, 2, 1);
    }
  } else {
    rect("#7b543937", u, v, 3, 1);
    rect("#fff4d66b", u+3, v-2, 2, 1);
  }
}
function ripe(crop, x, y) {
  const [color, shine] = [
    ["#f7d675","#fff2c4"],["#eaa73d","#ffe390"],["#ffc53c","#ffeb88"],
    ["#cc8d64","#f9c891"],["#f17632","#ffbc5e"],["#82b856","#cbeb7c"],
    ["#d83936","#ff9973"],["#3c9747","#95d261"],["#d02d38","#ff6643"],
    ["#9bc550","#dfed77"],["#ede6dc","#fff"],["#e97724","#ffb94a"],
    ["#39864b","#93c356"],["#e74258","#ffcd7e"],["#aac959","#e5ef8a"],
  ][crop];
  const p=(c,a,b,w=1,h=1)=>rect(c,x+a,y+b,w,h);
  p("#42363060",2,13,12,2);
  p("#345d32",7,4,2,10);
  p("#40763b",3,8,4,3); p("#579847",9,7,4,3);
  p("#9bce61",3,8,3); p("#add667",10,7,3);
  if (crop===0 || crop===1 || crop===14) {
    for (let i=0;i<3;i++) {
      const a=3+i*4,b=i===1?1:3;
      p("#529045",a+1,b+2,1,12-b);
      p(color,a,b,crop===14?2:3,crop===14?11:5);
      p(shine,a,b,1,4);
      if(crop===0) p(shine,a+2,b+3,2,3);
      if(crop===14) p("#658244",a,8,2);
    }
  } else if ([2,4,7,8].includes(crop)) {
    p(color,6,4,4,7); p(shine,6,4,2,5);
    p(color,7,11,2,3); p("#507631",5,2,6,2);
    if(crop===2) for(let b=5;b<11;b+=2) p("#cf7922",6,b,4);
    if(crop===8) p(color,9,12,3);
  } else if ([5,11,12].includes(crop)) {
    p("#345d32",2,7,12,6); p(color,3,6,10,7); p(color,5,5,6,9);
    for(let a=4;a<13;a+=3) p(shine,a,7,1,5);
    p(shine,5,6,3);
  } else {
    for(const [a,b] of [[2,4],[9,3],[6,9]]){
      p(color,a,b+1,5,3); p(color,a+1,b,3,5); p(shine,a+1,b+1,2);
      if(crop===13) p("#418043",a+1,b,3);
    }
  }
}
function plant(k, x, y) {
  if (k < 10) {
    rect("#76513b", x + 6, y + 9, 4, 7);
    const a = ["#30624d", "#39865b", "#65a047", "#a49037", "#427363"][k % 5];
    rect(a, x + 3, y + 3, 10, 10);
    rect(a, x + 5, y, 6, 4);
    rect(a, x + 1, y + 6, 14, k < 5 ? 5 : 7);
    rect("#a0cb69", x + 4, y + 4, 4, 3);
    if (k >= 5) rect("#f9bc63", x + 9, y + 8, 3, 3);
  } else if (k < 25) {
    rect("#49753c", x + 7, y + 7, 2, 7);
    const a = `hsl(${k * 47} 86% 76%)`;
    rect(a, x + 4, y + 4, 8, 4);
    rect(a, x + 6, y + 2, 4, 8);
    rect("#fff0ad", x + 7, y + 5, 2, 2);
  } else {
    const [w,h,offset] = [[12,9,2],[9,12,4],[13,6,1],[8,7,2],[11,10,4],[7,9,7],[14,8,1]][k-25];
    rect("#59645f", x+offset,y+16-h,w,h-2);
    rect("#98a69e", x+offset+1,y+14-h,w-3,h-4);
    rect("#d2d5c3", x+offset+2,y+14-h,3,2);
    if(k===28||k===30) rect("#727c79",x+(k===28?11:1),y+11,4,3);
  }
}
function draw() {
  if (!s || page !== "town") return;
  const room=s.room;
  const doorKey=JSON.stringify([s.id,s.x,s.y,room?.owner,room?.layer,s.near?.map(p=>p.id)]);
  if($("doors").dataset.key!==doorKey){
    $("doors").dataset.key=doorKey;
    const doors=$("doors");doors.replaceChildren();
    const actRoom=(label,task)=>button(doors,label,()=>act({type:"community",task}));
    if(room){
      actRoom("出门",{op:"exit"});
      for(const layer of [-1,0,1,2])if(layer!==room.layer)actRoom(layer+" 层",{op:"floor",layer});
    }else for(const p of [s,...(s.near||[])])if(s.x>=p.ox&&s.x<p.ox+16&&s.y>=p.oy&&s.y<p.oy+16)actRoom("进入 "+p.name+" 的家",{op:"enter",other:p.id});
  }
  if(room){
    rect("#153f43",0,0,960,540);
    for(let i=0;i<1024;i++){
      rect(inks[room.cells?.[i]||0],224+i%32*16,28+Math.floor(i/32)*16,15,15);
    }
    for(const o of room.objects||[]){
      const x=224+o.x*16,y=28+o.y*16;
      rect("#734632",x+1,y+1,14,14);ctx.fillStyle="#ffeebc";ctx.font="12px system-ui";ctx.fillText(o.kind[0],x+2,y+12);
    }
    rect("#e35429",226+room.x*16,30+room.y*16,12,12);
    ctx.fillStyle="white";ctx.font="15px system-ui";ctx.fillText(`室内 · ${room.layer} 层 · ${room.x}, ${room.y}`,12,19);
    return;
  }
  const [a, b] = camera();
  const px = (x) => (x - a) * 16,
    py = (y) => 28 + (y - b) * 16;
  rect("#153f43", 0, 0, 960, 540);
  for (let j = b; j < b + 32; j++)
    for (let i = a; i < a + 60; i++) {
      const ch = loadTile(Math.floor(i / 120), Math.floor(j / 120));
      if (!ch) continue;
      const t = ch.tiles[(j % 120) * ch.width + (i % 120)],
        x = px(i),
        y = py(j);
      ground(t, i, j, x, y);
      const k = ch.deco.get(j * 10000 + i);
      if (k !== undefined) plant(k, x, y);
    }
  ctx.save();
  ctx.beginPath();
  ctx.rect(0, 28, 960, 512);
  ctx.clip();
  const people = [...(s.near || []), s];
  for (const p of people) {
    if (p.exterior)
      p.exterior.forEach((v, i) => {
        if (v)
          rect(
            inks[v],
            px(p.ox + (i % 16)),
            py(p.oy + Math.floor(i / 16)),
            16,
            16,
          );
      });
    ctx.strokeStyle = p === s ? "#fff6b2" : "#cae1ca";
    ctx.lineWidth = 2;
    ctx.strokeRect(px(p.ox) + 1, py(p.oy) + 1, 254, 254);
    for (const [k, f] of Object.entries(p.fields || p.farm?.fields || {})) {
      const [i, j] = k.split(",").map(Number),
        x = px(i),
        y = py(j);
      rect(f.wet ? "#569baf" : "#93633c", x, y, 16, 16);
      for (let m = 2; m < 16; m += 5) rect("#35281735", x + 1, y + m, 14, 2);
      if (f.plant) {
        if (f.plant.ready <= now()) ripe(f.plant.crop, x, y);
        else rect("#b9eb70", x + 6, y + 7, 5, 5);
      }
    }
  }
  for (const p of people) {
    if (!p.online && p !== s) continue;
    const x = px(p.x),
      y = py(p.y);
    rect("#19434755", x + 1, y + 12, 14, 4);
    rect("#233745", x + 4, y + 4, 9, 11);
    rect(p === s ? "#f56741" : "#498ba8", x + 3, y + 5, 11, 7);
    rect("#ffe0ae", x + 4, y - 3, 9, 8);
    rect("#353945", x + 5, y, 2, 2);
    rect("#353945", x + 10, y, 2, 2);
    rect("#33546a", x + 2, y - 5, 13, 4);
    rect("#436b85", x + 4, y - 8, 9, 4);
    ctx.fillStyle = "#14363e";
    ctx.font = "bold 13px system-ui";
    ctx.fillText(p.name.slice(0, 10), x, y - 11);
  }
  ctx.strokeStyle = "#fff";
  ctx.strokeRect(px(selected[0]), py(selected[1]), 16, 16);
  ctx.restore();
  ctx.fillStyle = "#fff7dd";
  ctx.font = "15px system-ui";
  ctx.fillText(`${s.town}    ${s.x}, ${s.y}    ·    ${s.coins} 鲸币`, 12, 19);
}
const house = $("house"),
  paint = house.getContext("2d");
$("privacy").onchange=e=>act({type:"community",task:{op:"visit_policy",policy:e.target.value}});
$("place").onclick=()=>act({type:"community",task:{op:"furnish",layer:+$("floor").value,x:+$("fx").value,y:+$("fy").value,kind:$("fkind").value}});
function render() {
  if (!design) return;
  const n = Math.sqrt(design.cells.length),
    d = 512 / n;
  design.cells.forEach((v, i) => {
    paint.fillStyle = inks[v];
    paint.fillRect((i % n) * d, Math.floor(i / n) * d, d, d);
  });
  $("rev").textContent = "版本 " + design.revision;
  $("restore").disabled = design.revision < 1;
  $("undo").disabled = !history.length;
}
async function loadHome() {
  $("privacy").value=s.visits;
  const layer = +$("floor").value;
  design = null;
  history = [];
  paint.clearRect(0, 0, 512, 512);
  try {
    const data = await api("game/home/" + layer);
    if (layer === +$("floor").value) {
      design = { ...data, layer };
      render();
    }
  } catch (e) {
    notice(e.message);
  }
}
inks.forEach((v, i) => {
  const b = button($("inks"), "", () => {
    ink = i;
    for (const a of $("inks").children) a.classList.toggle("on", a === b);
  });
  b.title = i ? "颜色 " + i : "擦除";
  b.style.background = v;
  b.classList.toggle("on", i === ink);
});
function brush(e) {
  if (!design) return;
  const r = house.getBoundingClientRect(),
    n = Math.sqrt(design.cells.length),
    x = Math.floor((n * (e.clientX - r.left)) / r.width),
    y = Math.floor((n * (e.clientY - r.top)) / r.height);
  if (x >= 0 && x < n && y >= 0 && y < n) {
    design.cells[y * n + x] = ink;
    render();
  }
}
house.onpointerdown = (e) => {
  if (!design) return;
  house.setPointerCapture(e.pointerId);
  if (history.length >= 32) history.shift();
  history.push(design.cells.slice());
  brush(e);
};
house.onpointermove = (e) => {
  if (house.hasPointerCapture(e.pointerId)) brush(e);
};
$("floor").onchange = loadHome;
$("undo").onclick = () => {
  if (history.length) {
    design.cells = history.pop();
    render();
  }
};
$("save").onclick = async () => {
  if (design && (await act({ type: "design", ...design }))) loadHome();
};
$("restore").onclick = async () => {
  if (
    design &&
    (await act({
      type: "restore",
      layer: design.layer,
      revision: design.revision,
      source: design.revision - 1,
    }))
  )
    loadHome();
};
$("who").onchange = () => {
  $("messages").replaceChildren();
  $("body").value = "";
  $("profile").replaceChildren();
  $("compose").hidden = true;
  $("attachment").value = "";
  peer = $("who").value;
  feed();
};
async function upload(kind, file) {
  if (!file.size || file.size > 4194304) throw Error("文件不能为空或超过 4 MiB");
  return (await api("files/" + kind, file)).id;
}
async function showAvatar(parent, id) {
  if (!s.uploads || !id) return;
  const img = document.createElement("img");
  img.className = "avatar";
  img.alt = "";
  parent.prepend(img);
  try {
    const file = await api("files/" + id);
    if (!img.isConnected) return;
    const url = URL.createObjectURL(file);
    img.onload = img.onerror = () => URL.revokeObjectURL(url);
    img.src = url;
  } catch { img.remove(); }
}
async function downloadFile(id) {
  try {
    const file = await api("files/" + id);
    const link = document.createElement("a");
    link.href = URL.createObjectURL(file);
    link.download = "附件-" + id + ".bin";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 2000);
  } catch (err) { notice(err.message); }
}
let keyView = 0;
function forgetKey() {
  $("keyValue").value = "";
  $("keyOnce").hidden = true;
}
function closeKeys() {
  keyView++;
  forgetKey();
  $("keyName").value = "";
  $("agentKeys").open = false;
  $("agentKeys").hidden = true;
  $("keyList").replaceChildren();
}
async function listKeys() {
  const view = ++keyView;
  try {
    const {items} = await api("auth/agent-keys");
    if (view !== keyView) return;
    const box = $("keyList");
    box.replaceChildren();
    if (!items.length) line(box, "暂无密钥");
    for (const item of items) {
      const row = line(box, `${item.name} · ${new Date(item.created_at * 1000).toLocaleString()}`);
      const revoke = button(row, "吊销", async () => {
        if (!confirm(`吊销「${item.name}」并结束关联的 Agent 会话？`)) return;
        revoke.disabled = true;
        try {
          await api("auth/agent-keys/" + encodeURIComponent(item.id), undefined, true, true, "DELETE");
          if (view !== keyView) return;
          forgetKey();
          await listKeys();
        } catch (e) { notice(e.message); revoke.disabled = false; }
      });
    }
  } catch (e) { if (view === keyView) notice(e.message); }
}
$("forgetKey").onclick = forgetKey;
$("agentKeys").ontoggle = () => {
  if ($("agentKeys").open) listKeys();
  else { keyView++; forgetKey(); }
};
$("createKey").onsubmit = async (event) => {
  event.preventDefault();
  const submit = event.submitter;
  if (submit.disabled) return;
  submit.disabled = true;
  const view = keyView;
  forgetKey();
  try {
    const result = await api("auth/agent-keys", {name: $("keyName").value.trim()});
    if (view !== keyView || !$("agentKeys").open) return;
    $("keyName").value = "";
    $("keyValue").value = result.key;
    $("keyOnce").hidden = false;
    await listKeys();
  } catch (e) { notice(e.message); }
  finally { submit.disabled = false; }
};
async function feed() {
  if (!s || $("social").hidden) return;
  if (desktop || page !== "board" || peer !== s.id) closeKeys();
  else $("agentKeys").hidden = false;
  const n = ++feedId,
    channel = page === "friends" ? "hall" : page;
  try {
    const data = await api(
      "social?channel=" +
        (!peer && channel === "dm" ? "hall" : channel) +
        "&other=" +
        encodeURIComponent(peer),
    );
    if (n !== feedId || $("social").hidden) return;
    const members = data.members,
      unread = members.reduce((a, b) => a + b.unread, 0);
    $("tabs").querySelector("[data-key=dm]").textContent =
      "私聊" + (unread ? ` (${unread})` : "");
    $("amount").hidden = page !== "help";
    $("amount").disabled = page !== "help";
    $("fileBox").hidden = !s.uploads || page === "help";
    $("who").hidden = !["board", "dm"].includes(page);
    $("who").replaceChildren(
      new Option(
        page === "board" ? "我的留言板" : "选择好友",
        page === "board" ? s.id : "",
      ),
      ...members
        .filter((m) => page !== "dm" || m.status === "friend")
        .map(
          (m) => new Option(m.name + (m.unread ? " · " + m.unread : ""), m.id),
        ),
    );
    $("who").value = peer;
    $("summary").textContent = channel === "help"
      ? `今日悬赏收入 ${s.bounty_earned} / ${s.economy.bounty_cap} 鲸币 · 北京时间零点重置` : "";
    const box = $("messages"),
      profile = $("profile");
    box.replaceChildren();
    profile.replaceChildren();
    $("compose").hidden = page === "friends" || (page === "dm" && !peer);
    if (page === "friends") {
      for (const m of members) {
        const l = line(box, m.name + " · " + (m.bio || "没有简介"));
        const rel = (t, op) =>
          button(l, t, () => act({ type: "relation", op, other: m.id }));
        if (m.status === "blocked") {
          rel("解除拉黑", "unblock");
          continue;
        }
        if (m.status === "incoming") rel("同意", "accept");
        if (!m.status) rel("加好友", "request");
        else
          rel(
            m.status === "requested"
              ? "撤回申请"
              : m.status === "incoming"
                ? "拒绝"
                : "删除好友",
            "remove",
          );
        if (m.status === "friend")
          button(l, "私聊", () => {
            show("dm");
            peer = m.id;
            feed();
          });
        rel("拉黑", "block");
      }
      if (!members.length) box.textContent = "暂无其他居民";
      return;
    }
    if (page === "board") {
      const who = peer === s.id ? s : members.find((m) => m.id === peer);
      if (who) {
        const l = line(profile, who.name + " · " + (who.bio || "没有简介"));
        showAvatar(l, who.avatar);
        if (who === s && s.uploads) {
          const input = document.createElement("input");
          input.type = "file";
          input.hidden = true;
          input.accept = "image/jpeg,image/png,image/webp";
          input.onchange = async () => {
            if (!input.files.length) return;
            try {
              await upload("avatar", input.files[0]);
              await refresh();
              await feed();
            } catch (err) { notice(err.message); }
          };
          l.append(input);
          button(l, "更换头像", () => input.click());
        }
        if (who === s)
          button(l, "编辑简介", () => {
            const text = prompt("简介", s.bio);
            if (text !== null) act({ type: "bio", text });
          });
      }
    }
    if (page === "dm" && !peer) return;
    for (const m of data.items) {
      const l = line(
        box,
        `${m.name} · ${new Date(m.at * 1000).toLocaleString()}　${m.text}`,
      );
      if (s.uploads && m.attachment)
        button(l, "下载附件", () => downloadFile(m.attachment));
      if (channel === "help" && m.reward) {
        l.append(` · #${m.id} 悬赏 ${m.reward} 鲸币`);
        const op = (title, op) =>
          button(l, title, () => act({ type: "bounty", id: m.id, op }));
        if (m.closed) l.append(m.settled ? " · 已结算" : " · 已退回");
        else if (!m.worker) {
          if (m.sender === s.id) op("撤销并退款", "cancel");
          else op("接取", "claim");
        } else {
          l.append(" · 承接人 " + m.worker_name);
          if (m.sender === s.id) op("验收并付款", "pay");
          if (m.worker === s.id) op("放弃承接", "withdraw");
        }
      } else if (channel === "help") {
        if (m.closed) l.append(" · 已解决");
        else if (m.sender === s.id)
          button(l, "标记解决", () => act({ type: "close", id: m.id }));
      }
      if (m.sender !== s.id)
        button(l, "举报", () => act({ type: "report", id: m.id }));
    }
    if (!data.items.length) box.textContent = "还没有消息";
    box.scrollTop = box.scrollHeight;
    if (
      page === "dm" &&
      members.find((m) => m.id === peer)?.unread &&
      data.items.length
    ) {
      const through = data.items.at(-1).id,
        other = peer;
      const remaining =
        members.find((m) => m.id === other).unread -
        data.items.filter((m) => m.sender === other && !m.seen).length;
      box.scrollTop = 0;
      button(
        profile,
        remaining > 0
          ? `本页已读，继续查看（剩 ${remaining} 条）`
          : "本页标为已读",
        () => act({ type: "read", other, through }),
      );
    }
  } catch (e) {
    notice(e.message);
  }
}
$("compose").onsubmit = async (e) => {
  e.preventDefault();
  if ($("compose").hidden || writing || e.submitter?.disabled) return;
  const text = $("body").value;
  const amount = page === "help" ? +$("amount").value : 0;
  const channel = page, recipient = peer, session = epoch;
  const submit = $("compose").querySelector("button");
  if (submit.disabled) return;
  submit.disabled = true;
  try {
    const file = $("fileBox").hidden ? null : $("attachment").files[0];
    const attachment = file ? await upload("attachment", file) : undefined;
    if (channel !== page || recipient !== peer || epoch !== session) return;
    const ok = await act(amount ? { type: "offer", text, amount } :
      {type:"say", channel, target:recipient || null, text, attachment});
    if (ok && page === channel && recipient === peer && epoch === session) {
      if ($("body").value === text) $("body").value = "";
      $("amount").value = "";
      $("attachment").value = "";
    }
  } catch (err) { notice(err.message); }
  finally { submit.disabled = false; }
};
setInterval(() => {
  timer();
  if (s && page === "town") draw();
}, 1000);
setInterval(() => {
  if (s && !writing && !document.hidden) {
    refresh();
    feed();
  }
}, 10000);
setInterval(() => chunks.clear(), 60000);
if (desktop) {
  $("entry").hidden = true;
  notice("正在读取小镇…");
  api("game/state").then(startGame).catch(e => notice(e.message));
}
