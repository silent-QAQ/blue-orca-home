let selected,
  lastStep = 0,
  direction = "",
  walking = false,
  lastJob;
const cache = new Map(),
  chunkAt = (x) => Math.floor((x + 5000) / 120);
function clearWorld() {
  selected = lastJob = null;
  cache.clear();
  for (const i of sprites.values()) i?.close();
  sprites.clear();
  animations.clear();
}
async function loadChunks(s) {
  const { location: l, window: w, view_epoch: e } = s,
    session = epoch,
    keys = new Set(),
    chunks = [];
  for (let y = chunkAt(l.y - 16); y <= chunkAt(l.y + 15); y++)
    for (let x = chunkAt(l.x - 30); x <= chunkAt(l.x + 29); x++) {
      if (x < w.min_cx || x > w.max_cx || y < w.min_cy || y > w.max_cy)
        continue;
      const key = `${esc(l.world_id)}/chunks/${x}/${y}?view_epoch=${e}`;
      keys.add(key);
      let d = cache.get(key);
      if (!d || now() - d.time > 8000) {
        const data = await api("worlds/" + key);
        if (session !== epoch || state !== s) return [];
        d = { time: now(), data };
        cache.set(key, d);
      }
      chunks.push(d.data);
    }
  for (const k of cache.keys()) if (!keys.has(k)) cache.delete(k);
  return chunks;
}
function landscape(g, chunks, l, towers, exterior) {
  const px = (x) => (x - l.x + 30) * 16,
    py = (y) => (y - l.y + 16) * 16 + 28;
  function rect(c, x, y, w, h) {
    g.fillStyle = c;
    g.fillRect(x, y, w, h);
  }
  rect("#214450", 0, 0, 960, 540);
  for (const d of chunks) {
    for (let j = 0; j < d.height; j++)
      for (let i = 0; i < d.width; i++) {
        const x = px(d.origin_x + i),
          y = py(d.origin_y + j);
        if (x < 0 || x >= 960 || y < 28 || y >= 540) continue;
        const k = d.tiles[j * d.width + i],
          r = ((d.origin_x + i) * 37 + (d.origin_y + j) * 13) & 7;
        rect(
          [
            "#94c760",
            "#ecd395",
            "#b68e64",
            "#65b9cb",
            "#3887b2",
            "#d5b981",
            "#60a662",
          ][k],
          x,
          y,
          16,
          16,
        );
        rect(
          k === 3 || k === 4 ? "#b6ebe5" : "#ffffff45",
          x + r,
          y + 3 + r,
          5,
          2,
        );
        rect("#173a3626", x + 12 - r, y + 11, 3, 2);
      }
  }
  for (const d of chunks) {
    for (const a of [
      ...d.home_cells,
      ...d.farm_cells,
      ...d.market_cells,
      ...d.facility_cells,
    ]) {
      const x = px(a.x),
        y = py(a.y);
      rect(
        a.venue_id
          ? "#ca7240"
          : a.facility
            ? "#a581b4"
            : a.door
              ? "#593e2b"
              : a.passage
                ? "#ead09d"
                : a.project_id
                  ? "#bc9972"
                  : a.ditch
                    ? "#51a8b7"
                    : a.wet
                      ? "#6ca5a5"
                      : d.farm_cells.includes(a)
                        ? "#906143"
                        : "#984a46",
        x,
        y,
        16,
        16,
      );
      rect("#ffffff35", x, y, 16, 2);
      if (a.rgba != null && (!exterior || a.owner !== state.resident_id)) {
        rect("#" + a.rgba.toString(16).padStart(8, "0"), x, y, 16, 16);
      }
      if (a.crop != null) {
        rect("#36692f", x + 6, y + 5, 4, 10);
        rect(`hsl(${a.crop * 24} 85% 65%)`, x + 4, y + 3, 8, 6);
      }
    }
    for (const [u, v] of d.village_entries)
      rect("#fdd943", px(u), py(v), 16, 16);
    for (const o of d.decorations) {
      const x = px(o.x),
        y = py(o.y),
        k = o.kind;
      if (x < 0 || x >= 960 || y < 28 || y >= 540) continue;
      if (k < 10) {
        rect("#76482f", x + 6, y + 8, 4, 8);
        for (let j = 0; j < 3; j++) {
          const w = 3 + ((j + k) % 3) * 2;
          rect(
            `hsl(${80 + k * 9} 44% ${28 + j * 8}%)`,
            x + 8 - w,
            y + 7 - j * 4,
            w * 2,
            5,
          );
        }
      } else if (k < 25) {
        rect("#307436", x + 7, y + 8, 2, 7);
        rect(`hsl(${k * 43} 88% 71%)`, x + 5, y + 5, 7, 6);
        rect("#ffef8e", x + 7, y + 7, 3, 2);
      } else {
        rect("#59666b", x + 1, y + 8, 14, 6);
        rect("#a3b2aa", x + 2, y + 3 + (k % 6), 8 + (k % 5), 6);
        rect(
          o.item === "iron_ore" ? "#ffb588" : "#dbe0ce",
          x + 4,
          y + 5 + (k % 6),
          5,
          2,
        );
      }
    }
  }
  for (const t of towers) {
    const x = px(t.x),
      y = py(t.y);
    g.strokeStyle = "#ffe78a";
    g.strokeRect(x - 240, y - 240, 480, 480);
    rect("#626078", x - 12, y - 36, 40, 52);
    rect("#b9f7ef", x - 6, y - 31, 28, 20);
    rect("#f2d580", x - 16, y - 42, 48, 8);
  }
  if (exterior) {
    const h = state.home;
    for (const cell of exterior.cells)
      rect(
        "#" + cell.rgba.toString(16).padStart(8, "0"),
        px(h.cx - h.size / 2 + cell.x),
        py(h.cy - h.size / 2 + cell.y),
        16,
        16,
      );
  }
}
function inspectTile(p, chunks) {
  const { x, y } = selected,
    a = { x, y },
    at = (o) => o.x === x && o.y === y,
    d = chunks.find(
      (d) =>
        x >= d.origin_x &&
        y >= d.origin_y &&
        x < d.origin_x + d.width &&
        y < d.origin_y + d.height,
    );
  if (!d) return;
  const item = d.decorations.find(at),
    f = d.farm_cells.find(at),
    h = d.home_cells.find(at),
    r = d.residents.find(at);
  p.replaceChildren();
  el(
    p,
    "h3",
    `${x}, ${y} · ${["草地", "沙地", "泥土", "浅水", "深水", "道路", "森林"][d.tiles[(y - d.origin_y) * d.width + x - d.origin_x]]} ${r?.name || ""}`,
  );
  if (item?.item)
    action(p, "采集 " + nameOf(item.item), "work.gather", {
      ...a,
      generation: item.generation,
    });
  if (h?.project_id)
    action(p, "帮工", "home.assist", { project_id: h.project_id });
  if (f) info(p, "田地详情", f);
  for (const [k, t] of Object.entries({
    "work.fish": "钓鱼",
    "farm.till": "开田",
    "farm.ditch": "挖渠",
    "farm.fill": "填渠",
    "farm.harvest": "收获",
    "farm.abandon": "弃种",
    "farm.release": "退田",
  }))
    if (state.allowed_actions.includes(k)) action(p, t, k, a);
  fields(
    p,
    "播种",
    {
      crop: Object.fromEntries(
        catalog.crops.map((c) => [
          c.id,
          `${c.name} · ${c.wet ? "水" : "旱"} · ${c.seed_coins} 鲸币`,
        ]),
      ),
    },
    ({ crop }) =>
      act("farm.sow", {
        ...a,
        crop: +crop,
        crop_version: catalog.crops.find((c) => c.id === +crop).version,
      }),
  );
  if (!state.home) {
    button(p, "以此格为中心建房", () => openPage("home"));
    button(p, "申请建房许可", () =>
      act("village.permit.request", {
        purpose: "build",
        x1: x - 3,
        x2: x + 2,
        y1: y - 3,
        y2: y + 2,
        door_x: x,
      }),
    );
  }
}
async function step(dx, dy) {
  if (screenId !== "world" || walking || busy || Date.now() - lastStep < 670)
    return;
  const n = view;
  walking = true;
  lastStep = Date.now();
  direction = dy ? (dy < 0 ? "north" : "south") : dx < 0 ? "west" : "east";
  try {
    await act("move.step", { dx, dy }, state.revision, false);
    if (n === view) {
      selected = null;
      await openPage("world");
    }
  } finally {
    walking = false;
  }
}
document.addEventListener("keydown", (e) => {
  if (
    !state ||
    screenId !== "world" ||
    /INPUT|TEXTAREA|SELECT/.test(e.target.tagName) ||
    e.ctrlKey ||
    e.metaKey ||
    e.altKey
  )
    return;
  const v = {
    ArrowUp: [0, -1],
    ArrowDown: [0, 1],
    ArrowLeft: [-1, 0],
    ArrowRight: [1, 0],
    w: [0, -1],
    a: [-1, 0],
    s: [0, 1],
    d: [1, 0],
  }[e.key];
  if (v) {
    e.preventDefault();
    guard(() => step(...v));
  }
});
async function world(p, _page, previousMap) {
  const s = state,
    l = s.location,
    n = view;
  const canvas = el(p, "canvas");
  canvas.id = "map";
  canvas.width = 960;
  canvas.height = 540;
  const g = canvas.getContext("2d");
  g.imageSmoothingEnabled = false;
  if (previousMap) g.drawImage(previousMap, 0, 0);
  const grid = el(p, "div", "", "grid"),
    left = section(grid, "移动 · 方向键 / WASD"),
    pad = el(left, "div", "", "pad"),
    panel = section(grid, "点选地图地格");
  for (const cell of [
    null,
    ["↑", 0, -1],
    null,
    ["←", -1, 0],
    ["◎", 0, 0],
    ["→", 1, 0],
    null,
    ["↓", 0, 1],
  ])
    if (cell) {
      const [t, x, y] = cell;
      button(pad, t, () => (x || y ? step(x, y) : openPage("world")));
    } else el(pad, "span");
  line(
    left,
    `田契 ${s.deeds.available}/${s.deeds.total} · ${l.protected ? "塔保护区" : "野外"} · 下段天气 ${nameOf(s.weather.next)} ${date(s.weather.changes_at)}`,
  );
  if (s.work)
    action(
      line(
        left,
        `${nameOf(s.work.item || s.work.type)} · ${date(s.work.finish_at || s.work.finish_at_ms)}`,
      ),
      "停止",
      "work.stop",
      { work_id: s.work.work_id },
    );
  const h = s.home,
    near =
      h &&
      Math.abs(h.cx - l.x) < 31 + h.size / 2 &&
      Math.abs(h.cy - l.y) < 17 + h.size / 2;
  const [chunks, travel, exterior] = await Promise.all([
    loadChunks(s),
    api("game/travel"),
    near ? api("game/home/canvas/exterior").catch(() => null) : null,
  ]);
  if (n !== view) return;
  const bg = document.createElement("canvas");
  bg.width = 960;
  bg.height = 540;
  landscape(bg.getContext("2d"), chunks, l, travel.towers, exterior);
  if (
    !selected ||
    Math.abs(selected.x - l.x) > 29 ||
    Math.abs(selected.y - l.y) > 15
  )
    selected = { x: l.x, y: l.y };
  inspectTile(panel, chunks);
  canvas.onclick = (e) => {
    if (n !== view) return;
    const r = canvas.getBoundingClientRect(),
      y = ((e.clientY - r.top) * 540) / r.height - 28;
    if (y < 0) return;
    selected = {
      x: l.x - 30 + Math.floor(((e.clientX - r.left) * 60) / r.width),
      y: l.y - 16 + Math.floor(y / 16),
    };
    inspectTile(panel, chunks);
  };
  let moving = Date.now() - lastStep < 700,
    events = moving
      ? ["moving", direction]
      : s.work
        ? ["working"]
        : s.vehicle
          ? ["driving"]
          : ["stopped"];
  if (lastJob && lastJob !== s.work?.work_id) events.unshift("finished");
  lastJob = s.work?.work_id;
  function frame() {
    if (!p.isConnected || n !== view) return;
    g.drawImage(bg, 0, 0);
    g.font = "14px sans-serif";
    g.fillStyle = "white";
    for (const d of chunks)
      for (const r of d.residents) {
        const x = (r.x - l.x + 30) * 16,
          y = (r.y - l.y + 16) * 16 + 28;
        if (x >= -16 && x <= 960 && y >= 12 && y <= 556) {
          drawResident(g, r, x, y, []);
          g.fillText(r.name, x, y - 17);
        }
      }
    if (moving && Date.now() - lastStep >= 700) {
      events = ["stopped"];
      moving = false;
    }
    drawResident(g, { ...s, id: s.resident_id }, 480, 284, events);
    events = [];
    const tick = Math.floor(now() / 80);
    if (s.weather.current === "fog") {
      g.fillStyle = "#effafa35";
      g.fillRect(0, 28, 960, 512);
    } else if (
      s.weather.current === "rain" ||
      s.weather.current === "starlight"
    ) {
      const rain = s.weather.current === "rain";
      g.fillStyle = rain ? "#ceeaff96" : "#fff1a4bc";
      for (let k = 0; k < 95; k++)
        if (rain || (k + Math.floor(tick / 7)) % 3 === 0)
          g.fillRect(
            (k * 313) % 960,
            28 + ((k * 127 + (rain ? tick * 7 : 0)) % 512),
            2,
            rain ? 8 : 2,
          );
    }
    g.strokeStyle = "white";
    g.lineWidth = 2;
    g.strokeRect(
      (selected.x - l.x + 30) * 16,
      (selected.y - l.y + 16) * 16 + 28,
      16,
      16,
    );
    g.fillStyle = "#183e44";
    g.fillRect(0, 0, 960, 28);
    g.fillStyle = "#fff";
    g.font = "16px sans-serif";
    g.fillText(
      `${l.world_id}   ${l.x}, ${l.y}    ${nameOf(s.weather.current)}    ${s.wallet.available_coins} 鲸币    ${l.tower_id || l.market_venue_id || ""}`,
      12,
      20,
    );
    setTimeout(frame, 80);
  }
  frame();
  const b = section(p, "传送");
  line(
    b,
    `回家可用 ${date(s.cooldowns.home_ready_at)} · 赴塔可用 ${date(s.cooldowns.tower_ready_at)}`,
  );
  function jump(t, args) {
    button(b, t, () => {
      selected = null;
      return act("move.teleport", args);
    });
  }
  if (s.residence) jump("回家", { mode: "home" });
  for (const t of travel.towers)
    jump(t.name, { mode: "tower", target_id: t.id });
  function villages(v) {
    for (const m of v.villages)
      jump(m.name, { mode: "village", target_id: m.id });
    if (v.next_after)
      button(b, "更多村庄", async () =>
        villages(await api("game/travel?after=" + esc(v.next_after))),
      );
  }
  villages(travel);
}
