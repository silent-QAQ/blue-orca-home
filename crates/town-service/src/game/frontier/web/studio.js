const sprites = new Map(),
  animations = new Map();
const defaultSprite = new Image();
defaultSprite.src = "/resident-default.png";
async function getSprite(id) {
  return createImageBitmap(await api("game/appearance/images/" + esc(id)));
}
function drawResident(ctx, r, x, y, events) {
  const a = r.appearance;
  let img = defaultSprite,
    mirror = false;
  if (a?.states) {
    let run = animations.get(r.id);
    if (!run || run.version !== r.appearance_version) {
      run = { id: a.entry, time: now(), version: r.appearance_version };
      animations.set(r.id, run);
    }
    for (const event of [...events, "timer"]) {
      const t = (a.transitions || [])
        .filter(
          (t) =>
            t.from === run.id &&
            t.when === event &&
            (event !== "timer" || now() - run.time >= t.after_ms),
        )
        .sort((a, b) => (b.priority || 0) - (a.priority || 0))[0];
      if (t) {
        run.id = t.to;
        run.time = now();
      }
    }
    const s = a.states.find((s) => s.id === run.id),
      length = s.frames.reduce((n, f) => n + f.duration_ms, 0);
    let pos = Math.max(now() - run.time, 0);
    if (s.loop) pos %= length;
    const frame =
        s.frames.find((f) => (pos -= f.duration_ms) < 0) || s.frames.at(-1),
      id = a.images.find((i) => i.id === frame.image).asset_id;
    if (!sprites.has(id)) {
      const e = epoch;
      sprites.set(id, null);
      getSprite(id)
        .then((i) => {
          if (e === epoch) sprites.set(id, i);
          else i.close();
        })
        .catch(() => {});
    }
    img = sprites.get(id) || img;
    mirror = frame.mirror_x;
  }
  if (img.width) {
    ctx.save();
    ctx.translate(x + (mirror ? 24 : -8), y - 16);
    if (mirror) ctx.scale(-1, 1);
    ctx.drawImage(img, 0, 0, 32, 32);
    ctx.restore();
  }
}
function editor(p, size, cells = [], readOnly = false) {
  const c = el(p, "canvas", null, "pixel");
  c.width = c.height = size;
  const g = c.getContext("2d", { willReadFrequently: true });
  g.imageSmoothingEnabled = false;
  const changes = new Map();
  function paint(x, y, rgba) {
    g.clearRect(x, y, 1, 1);
    if (rgba & 255) {
      g.fillStyle = "#" + rgba.toString(16).padStart(8, "0");
      g.fillRect(x, y, 1, 1);
    }
  }
  cells.forEach((b) => paint(b.x, b.y, b.rgba));
  if (readOnly) return;
  const tools = bar(p),
    color = field(tools, "画笔颜色", "color", "#106361");
  let erase = false,
    previous;
  color.oninput = () => (erase = false);
  button(tools, "画笔", () => (erase = false));
  button(tools, "橡皮", () => (erase = true));
  button(tools, "导出 PNG", () => {
    const a = document.createElement("a");
    a.href = c.toDataURL();
    a.download = "town.png";
    a.click();
  });
  function draw(e) {
    const r = c.getBoundingClientRect(),
      x = Math.floor(((e.clientX - r.left) * size) / r.width),
      y = Math.floor(((e.clientY - r.top) * size) / r.height);
    if (x < 0 || x >= size || y < 0 || y >= size) return;
    const rgba = erase ? 0 : parseInt(color.value.slice(1) + "ff", 16),
      [px, py] = previous || [x, y],
      n = Math.max(1, Math.abs(x - px), Math.abs(y - py));
    for (let i = 1; i <= n; i++) {
      const u = Math.round(px + ((x - px) * i) / n),
        v = Math.round(py + ((y - py) * i) / n);
      paint(u, v, rgba);
      changes.set(u + v * size, { x: u, y: v, rgba });
    }
    previous = [x, y];
  }
  c.onpointerdown = (e) => {
    previous = null;
    c.setPointerCapture(e.pointerId);
    draw(e);
  };
  c.onpointermove = (e) => {
    if (c.hasPointerCapture(e.pointerId) && e.buttons) draw(e);
  };
  return { c, g, changes };
}
async function appearance(p, data) {
  const v = data || (await api("game/appearance")),
    box = section(p, "角色形象 · 32 × 32");
  const persistent = v.appearance?.states;
  line(
    box,
    persistent
      ? "当前使用自定义形象 · 版本 " + v.appearance_version
      : "当前使用默认形象",
  );
  if (persistent)
    action(
      box,
      "恢复默认",
      "appearance.publish",
      { default: true },
      v.appearance_version,
    );
  if (!v.uploads) {
    line(box, "当前服务器未开放贴图上传");
    return v;
  }
  const { c, g } = editor(box, 32),
    load = (img) => {
      g.clearRect(0, 0, 32, 32);
      g.drawImage(img, 0, 0, 32, 32);
    };
  button(box, "以默认角色为底稿", () => load(defaultSprite));
  const file = field(box, "导入 PNG", "file");
  file.accept = "image/png";
  file.onchange = () =>
    guard(async () => {
      const f = file.files[0];
      if (!f) return;
      if (f.size > 65536 || f.type !== "image/png")
        throw Error("仅限 64 KiB 以内的 PNG");
      const i = await createImageBitmap(f);
      if (i.width !== 32 || i.height !== 32) throw Error("贴图必须为 32 × 32");
      load(i);
      i.close();
    });
  const manifest = persistent
    ? v.appearance
    : {
        entry: "idle",
        images: [],
        states: [{ id: "idle", loop: true, frames: [] }],
        transitions: [],
      };
  const row = bar(box),
    text = el(box, "textarea");
  text.value = JSON.stringify(manifest, null, 2);
  text.setAttribute("aria-label", "形象状态机");
  function list(m) {
    row.replaceChildren();
    for (const i of m.images)
      button(row, "载入 " + i.id, async () => {
        const img = await getSprite(i.asset_id);
        load(img);
        img.close();
      });
  }
  list(manifest);
  fields(box, "添加为一帧", { id: "贴图名称" }, async ({ id }) => {
    const m = JSON.parse(text.value);
    if (m.images.length >= 10 || m.images.some((i) => i.id === id))
      throw Error("最多 10 张，请使用不同名称");
    const png = await new Promise((resolve) => c.toBlob(resolve));
    const r = await api("game/appearance/images", png);
    m.images.push({ id, asset_id: r.asset_id });
    m.states
      .find((s) => s.id === "idle")
      .frames.push({ image: id, duration_ms: 350 });
    text.value = JSON.stringify(m, null, 2);
    list(m);
  });
  line(
    box,
    '可编辑上方状态机，最多 10 张贴图。连线示例：{"from":"idle","to":"walk","when":"moving"}。事件：moving / stopped / working / driving / finished / north / south / west / east / timer（需 after_ms）。',
  );
  button(box, "发布形象", () =>
    act("appearance.publish", JSON.parse(text.value), v.appearance_version),
  );
  return v;
}
function gallery(p, h) {
  const b = section(p, "家园作品"),
    nav = bar(b),
    panel = el(b, "div"),
    labels = {
      exterior: "外观",
      f1: "一层",
      b1: "地下层",
      f2: "二层",
      f3: "三层",
      f4: "四层",
      roof: "屋顶",
    };
  let seq = 0;
  for (const layer of h.layers)
    button(nav, labels[layer], async () => {
      const n = ++seq,
        url = "game/home/canvas/" + layer,
        v = await api(url);
      if (n !== seq) return;
      panel.replaceChildren();
      const page = el(panel, "div");
      el(page, "p", `${labels[layer]} · ${v.size} × ${v.size}`);
      const { changes } = editor(page, v.size, v.cells);
      button(page, "保存绘画", () => {
        if (!changes.size) throw Error("尚未绘制");
        return act(
          "home.save",
          { layer, cells: [...changes.values()] },
          v.version,
        );
      });
      const preview = el(page, "div");
      function history(data) {
        for (const m of data.history)
          button(
            page,
            "版本 " + m.sequence + " · " + date(m.saved_at),
            async () => {
              const { blueprint: d } = await api(
                url + "?sequence=" + m.sequence,
              );
              preview.replaceChildren();
              editor(preview, d.size, d.cells, true);
              action(
                preview,
                "恢复这个版本",
                "home.restore",
                { layer, sequence: d.sequence },
                v.version,
              );
            },
          );
        if (data.next_before)
          button(page, "更早版本", async () =>
            history(await api(url + "?before=" + data.next_before)),
          );
      }
      history(v);
    });
}
