let tripCorner, selected,
  lastStep = 0,
  direction = "",
  walking = false,
  lastJob;
const cache = new Map(),
  chunkAt = (x) => Math.floor((x + 5000) / 120);
function mapEditing() {
  const map = $('map');
  return !!map && !!(map.dataset.dragging || map.dataset.touchArea || tripCorner ||
    $('content').querySelector('input:focus,select:focus,textarea:focus,[data-edited],details[open]'));
}
function clearWorld() {
  tripCorner = selected = lastJob = null;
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
// Advisory only: walk on the loaded map, never submit moves from a preview.
let walkPreview = [];
function routePreview(chunks, start, goal, adjacent=false) {
  const key = (x,y) => `${x}:${y}`;
  const walls = new Set();
  for (const chunk of chunks) {
    for (const h of chunk.home_cells) if (!h.door && !h.passage) walls.add(key(h.x,h.y));
    for (const d of chunk.decorations) if (d.kind < 10 || d.kind >= 25) walls.add(key(d.x,d.y));
  }
  const q=[{x:start.x,y:start.y,parent:-1}], seen=new Set([key(start.x,start.y)]);
  for(let i=0;i<q.length;i++) {
    const here=q[i];
    if(Math.abs(here.x-goal.x)+Math.abs(here.y-goal.y)===(adjacent ? 1 : 0)) {
      const path=[];
      for(let j=i;j>=0;j=q[j].parent) path.push(q[j]);
      return path.reverse();
    }
    for(const [dx,dy] of [[1,0],[0,1],[-1,0],[0,-1]]) {
      const x=here.x+dx,y=here.y+dy,k=key(x,y);
      if(seen.has(k) || walls.has(k) || Math.abs(x-start.x)>96 || Math.abs(y-start.y)>96) continue;
      seen.add(k);
      const c=chunks.find(t=>x>=t.origin_x && x<t.origin_x+t.width && y>=t.origin_y && y<t.origin_y+t.height);
      if(!c || [3,4].includes(c.tiles[(y-c.origin_y)*c.width+x-c.origin_x])) continue;
      q.push({x,y,parent:i});
    }
  }
  return [];
}
function tripAreaWarning([left, top, right, bottom], {x, y}) {
  if (right - left >= 64 || bottom - top >= 64)
    return '选区每边最多 64 格，请点更近的另一角。';
  if (left < x - 80 || right > x + 80 || top < y - 80 || bottom > y + 80)
    return '选区超出当前位置 80 格，请取消选区并走近后重选。';
  return '';
}
function tripContext(plan) {
  if (plan.irrigate) return ` · 智能引水至田地 (${plan.irrigate.join(', ')}) · 通水即停`;
  if (plan.seed) {
    const {crop, price} = plan.seed;
    const name = catalog.crops.find(c => c.id === crop)?.name ?? `作物编号 ${crop}`;
    return ` · ${name} · 下单时 ${price} 鲸币/格 · 原计划上限 ${price * plan.targets.sow} 鲸币`;
  }
  return '';
}
function inspectTile(p, chunks) {
  walkPreview=[];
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
  const water = [3,4].includes(d.tiles[(y-d.origin_y)*d.width+x-d.origin_x]);
  const blocked = water || (h && !h.door && !h.passage) || (item && (item.kind < 10 || item.kind >= 25));
  if (!tripCorner && (x!==state.location.x || y!==state.location.y)) {
    const task = water ? '钓鱼' : item?.item ? '采集' : '';
    walkPreview=routePreview(chunks,state.location,selected,!!task);
    if (task) {
      const end = walkPreview.at(-1);
      line(p, !end ? `当前地图内未找到可步行到达的${task}位置` :
        walkPreview.length === 1 ? `${task}预览 · 已在相邻格，无需步行` :
        `${task}预览 · 从当前位置步行 ${walkPreview.length-1} 步至相邻格 (${end.x}, ${end.y})`);
    } else {
      line(p,walkPreview.length ? `步行预览 · ${walkPreview.length-1} 步 · 从当前位置出发` : '当前地图内未找到直达陆路，可尝试相邻格作业');
    }
  }
  const trip = state.trip;
  const active = ['running','paused','full','unreachable'].includes(trip?.status);
  const submit = (plan) => active ? act('trip.enqueue',{trip:trip.trip,plan}) : act('trip.start',plan);
  const labels = {running:'执行中', paused:'已暂停', full:'背包已满', unreachable:'暂无可达目标', done:'已完成', cancelled:'已取消', expired:'已到期'};
  if (trip) {
    const progress = Object.entries(trip.plan.targets).map(([k,v]) => `${nameOf(k)} ${trip.gains[k] || 0}/${v}`);
    line(p, `${labels[trip.status]} · ${progress.join('，') || '步行'}${tripContext(trip.plan)} · ${trip.plan.area.join(', ')}`);
    const advice = {
      MANUAL:'已手动暂停，确认位置后可继续。',
      CONTROL_CHANGED:'控制权或世界已变化，请核对后继续。',
      CHANNEL_LIMIT:'渠长超过上限，请取消并提高格数或缩短路线。',
      NO_CHANNEL:'未找到引水通路，请框入水源、空地和目标田。',
      NO_FIELD:'目标田地已变化，请核对产权和位置。',
      NO_DEEDS:'田契不足。腾出田契后继续，或取消并缩小目标。',
      WATER_CONFLICT:'水路会影响邻居的作物。请协商后继续或改选路线。',
      PRICE_CHANGED:'种子报价已变。请取消旧计划，重新连接并确认新报价。',
      BAG_FULL:'请先整理背包，再继续任务。',
      INSUFFICIENT_FUNDS:'鲸币不足，请补足余额后继续。',
      NO_TARGET:'当前范围内没有符合条件的可达目标。请检查选区或等待资源恢复。',
      NOT_FISHABLE:'没有合适的岸边，请改选天然水域。',
      LIMIT_REACHED:'已达到时间或行动上限。请按剩余数量重新安排。',
      WATER_MISMATCH:'田地水况发生变化，请检查作物需要的水况。',
      SITE_OCCUPIED:'施工位置已被占用，请重新选择空地。',
      UNSUITABLE_LAND:'地形不适合施工，请重新选地。',
    };
    if (trip.reason) line(p,advice[trip.reason] || `任务条件已变化，请核对后再继续（${trip.reason}）。`);
    if (trip.status === 'running') action(p, '暂停任务', 'trip.pause', {trip:trip.trip});
    if (['paused','full','unreachable'].includes(trip.status)) action(p, '继续任务', 'trip.resume', {trip:trip.trip});
    if (['running','paused','full','unreachable'].includes(trip.status)) action(p, trip.queue.length ? '取消整组任务' : '取消任务', 'trip.cancel', {trip:trip.trip});
    if (active) line(p, `已安排 ${1+trip.queue.length}/10 · 整组截止 ${date(trip.expires)}`);
    trip.queue.forEach(({trip:entry,plan},i) => {
      const details = Object.entries(plan.targets).map(([k,v])=>`${nameOf(k)} × ${v}`).join('、');
      const row = line(p, `${i+2}. ${details || '步行'}${tripContext(plan)} · ${plan.area.join(', ')}`);
      if (i) action(row,'上移','trip.up',{trip:trip.trip,entry});
      if (i+1 < trip.queue.length) action(row,'下移','trip.down',{trip:trip.trip,entry});
      action(row,'移除','trip.remove',{trip:trip.trip,entry});
    });
    button(p, '刷新进度', () => {cache.clear(); return openPage('world');});
  }
  if (active ? trip.queue.length < 9 : !state.work) {
    line(p, '拖选区域，或设起点后点另一角。触屏拖选请先开启手指框选。');
    if (water) {
      const label = el(p,'label','钓鱼目标（条）');
      const count = el(label,'input');
      Object.assign(count,{type:'number',min:'1',max:'10000',value:'5',required:true});
      count.oninput = () => count.dataset.edited = 'yes';
      button(p,active ? '排队钓鱼' : '连续钓鱼', () => {
        if (count.reportValidity()) return submit({area:[x,y,x,y], targets:{fish:+count.value}});
      });
    }
    if (!blocked) button(p, active ? '排队走到这里' : '走到这里', () => submit({area:[x,y,x,y], targets:{}}));
    if (item?.item) button(p, active ? '排队采集此处' : '靠近并采集', () => submit({area:[x,y,x,y],targets:{[item.item]:1}}));
    button(p, tripCorner ? '取消选区' : '设为选区起点', () => {
      tripCorner = tripCorner ? null : {x,y};
      inspectTile(p,chunks);
    });
    if (tripCorner) {
      const area = [Math.min(x,tripCorner.x),Math.min(y,tripCorner.y),Math.max(x,tripCorner.x),Math.max(y,tripCorner.y)];
      line(p, `点地图另一角 · ${area[2]-area[0]+1} × ${area[3]-area[1]+1} 格。填新增数量，整次收获可能略超目标。关闭网页仍执行，最长 8 小时。`);
      const warning = tripAreaWarning(area, state.location);
      if (warning) {
        line(p, warning);
        return;
      }
      const counts = new Map();
      for (const chunk of chunks) for (const node of chunk.decorations) {
        if (!node.item || node.working || node.x<area[0] || node.x>area[2] || node.y<area[1] || node.y>area[3]) continue;
        counts.set(node.item, (counts.get(node.item) || 0) + 1);
      }
      const visible = [...counts].map(([kind,n])=>`${nameOf(kind)} ${n} 处`);
      line(p, `选区内空闲资源点：${visible.join('、') || '暂无'}。不含钓鱼点，实际收获以到达时为准。`);
      const farmBox = el(p,'details');
      el(farmBox,'summary','批量农务 · 仅本人田地');
      line(farmBox,'只收成熟作物，只在水况匹配的空田播种。无符合条件的田地时不会继续下一项。');
      const limit = el(el(farmBox,'label','最多处理格数'),'input');
      Object.assign(limit,{type:'number',min:'1',max:String((area[2]-area[0]+1)*(area[3]-area[1]+1)),value:'1',required:true});
      const cropMenu = el(el(farmBox,'label','选择种子'),'select');
      for(const c of catalog.crops) cropMenu.add(new Option(`${c.name} · ${c.wet?'水':'旱'} · ${c.seed_coins} 鲸币/格`,c.id));
      async function farmTrip(op) {
        if(!limit.reportValidity()) return;
        const plan={area,targets:{[op]:+limit.value}};
        if (['till','ditch'].includes(op) && !confirm(`在选区内${op==='till'?'开田':'挖渠'} ${limit.value} 格，按距离选取空地，可能改变邻近田地水况。确认安排？`)) return;
        if(op==='sow') {
          const c=catalog.crops.find(c=>c.id===+cropMenu.value);
          if(!confirm(`播种${c.name}，最多 ${limit.value} 格，总费用不超过 ${c.seed_coins*limit.value} 鲸币。确认安排？`)) return;
          plan.seed={crop:c.id,version:c.version,price:c.seed_coins,wet:c.wet};
        }
        const previous=tripCorner;
        tripCorner=null;
        try { await submit(plan); } catch(err) { if(p.isConnected) tripCorner=previous; throw err; }
      }
      line(farmBox,'开田或挖渠按目标格数执行，建议沿水源框选单行。田契不足或水路冲突时暂停。');
      const dry = state.fields.filter(f=>!f.wet && f.x>=area[0] && f.y>=area[1] && f.x<=area[2] && f.y<=area[3]);
      if (dry.length) {
        const dest=el(el(farmBox,'label','引水目标'),'select');
        dry.forEach((f,i)=>dest.add(new Option(`田地 ${f.x}, ${f.y}`,i)));
        line(farmBox,'请将水源、可挖空地和目标田框在一起。系统从水源侧逐格挖渠，田地变湿即停止。');
        button(farmBox,active?'排队引水':'智能引水',async()=>{
          if(!limit.reportValidity()) return;
          const f=dry[+dest.value];
          if(!confirm(`向 (${f.x}, ${f.y}) 引水，最多挖 ${limit.value} 格。连通后可能改变其他田地水况，确认施工？`)) return;
          const corner=tripCorner;
          tripCorner=null;
          try { await submit({area,targets:{ditch:+limit.value},irrigate:[f.x,f.y]}); }
          catch(err){if(p.isConnected) tripCorner=corner;throw err;}
        });
      }
      button(farmBox,active?'排队开田':'批量开田',()=>farmTrip('till'));
      button(farmBox,active?'排队挖渠':'批量挖渠',()=>farmTrip('ditch'));
      button(farmBox,active?'排队收获':'批量收获',()=>farmTrip('harvest'));
      button(farmBox,active?'排队播种':'批量播种',()=>farmTrip('sow'));
      const amounts = {};
      for (const k of ['wood','stone','iron_ore','herb','fish']) {
        const label = el(p,'label',nameOf(k)+' ');
        const input = amounts[k] = el(label,'input');
        Object.assign(input,{type:'number',min:'0',max:'10000',value:'0'});
      }
      if (!state.home && !active && !state.work) {
        const missing = (kind, required) => Math.max(0, required - state.inventory.reduce(
          (total, batch) => total + (batch.item === kind ? batch.quantity : 0), 0));
        const wood = missing('wood', 40), stone = missing('stone', 20);
        if (wood || stone) {
          line(p, `首宅还缺木材 ${wood}、石材 ${stone}。只填木石数量，其他目标不变。`);
          button(p, '填入首宅缺口', () => {
            amounts.wood.value = wood;
            amounts.stone.value = stone;
          });
        } else {
          line(p, '首宅木石已备齐，可前往合适的空地建家。');
        }
      }
      button(p,active ? '区域采集加入队列' : '开始区域采集',async () => {
        const targets = {};
        for (const [k,input] of Object.entries(amounts)) {
          if (!input.reportValidity()) return;
          if (+input.value) targets[k] = +input.value;
        }
        if (!Object.keys(targets).length) return notice('请至少填写一项目标数量');
        const missing = Object.keys(targets).filter(k => k !== 'fish' && !counts.has(k));
        if (missing.length && !confirm(`选区内暂未看到空闲的${missing.map(nameOf).join('、')}资源点。任务可能因找不到目标而暂停，仍要安排吗？`)) return;
        const corner = tripCorner;
        tripCorner = null;
        try { await submit({area,targets}); }
        catch (err) { if (p.isConnected) tripCorner = corner; throw err; }
      });
    }
  }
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
function bindMapGestures(canvas, p, s, n, inspect) {
  const l = s.location;
  let touchArea = false;
  canvas.style.touchAction = 'pan-y pinch-zoom';
  if ((!s.work || s.trip) && (navigator.maxTouchPoints || matchMedia('(any-pointer: coarse)').matches)) {
    const toggle = button(p, '开启手指框选', () => {
      if (drag || n !== view) return;
      touchArea = !touchArea;
      if (touchArea) canvas.dataset.touchArea = 'true';
      else delete canvas.dataset.touchArea;
      canvas.style.touchAction = touchArea ? 'none' : 'pan-y pinch-zoom';
      toggle.setAttribute('aria-pressed', String(touchArea));
      toggle.textContent = touchArea ? '退出手指框选，恢复滚动' : '开启手指框选';
    });
    toggle.setAttribute('aria-pressed', 'false');
    canvas.before(toggle);
  }
  function tile(e) {
    const r = canvas.getBoundingClientRect();
    const x = Math.floor((e.clientX-r.left)*60/r.width);
    const y = Math.floor(((e.clientY-r.top)*540/r.height-28)/16);
    if (x<0 || x>=60 || y<0 || y>=32) return null;
    return {x:l.x+x-30,y:l.y+y-16};
  }
  let drag;
  canvas.onpointerdown = e => {
    const start = tile(e);
    if (!start || n!==view || e.button!==0 || !e.isPrimary) return;
    canvas.setPointerCapture(e.pointerId);
    canvas.dataset.dragging='true';
    drag = {id:e.pointerId,start,old:selected,corner:tripCorner,
      x:e.clientX,y:e.clientY,area:e.pointerType!=='touch' || touchArea};
  };
  canvas.onpointermove = e => {
    if (drag?.id!==e.pointerId || n!==view) return;
    if (!drag.area) {
      if (Math.hypot(e.clientX-drag.x,e.clientY-drag.y)>10) drag.swiped=true;
      return;
    }
    if (s.work && !s.trip) return;
    const end = tile(e);
    if (!end || (end.x===drag.start.x && end.y===drag.start.y && !drag.moved)) return;
    drag.moved = true;
    tripCorner = drag.start;
    selected = end;
  };
  canvas.onpointercancel = canvas.onlostpointercapture = e => {
    if (drag?.id!==e.pointerId || n!==view) return;
    delete canvas.dataset.dragging;
    selected=drag.old;
    tripCorner=drag.corner;
    drag=null;
  };
  canvas.onpointerup = e => {
    if (drag?.id!==e.pointerId || n!==view) return;
    delete canvas.dataset.dragging;
    const end = tile(e);
    // A diagonal swipe can end without the browser taking over vertical scrolling.
    if (!drag.area && (drag.swiped || Math.hypot(e.clientX-drag.x,e.clientY-drag.y)>10)) {
      drag=null;
      return;
    }
    // A fast drag may deliver the final cell only on pointerup.
    if (end && drag.area && (!s.work || s.trip) &&
        (end.x!==drag.start.x || end.y!==drag.start.y)) tripCorner=drag.start;
    selected = end || (drag.moved ? selected : drag.old);
    drag = null;
    inspect();
  };
}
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
  const finish = s.work?.finish_at_ms ?? Date.parse(s.work?.finish_at);
  if (Number.isFinite(finish)) {
    const timer=line(p,'');
    function countdown() {
      if (n!==view || !p.isConnected) return;
      const sec=Math.max(0,Math.ceil((finish-now())/1000));
      timer.textContent=sec ? `本次作业剩余 ${Math.floor(sec/60)} 分 ${sec%60} 秒` : '本次作业到时，等待服务端结算';
      if(sec) setTimeout(countdown,500);
    }
    countdown();
  }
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
  bindMapGestures(canvas, p, s, n, () => inspectTile(panel, chunks));
  if (s.trip?.status==='running') {
    setTimeout(function refreshTrip() {
      if (n!==view || !p.isConnected) return;
      if (busy || mapEditing()) {
        setTimeout(refreshTrip,1000);
        return;
      }
      cache.clear();
      guard(() => openPage('world'));
    }, 3000);
  }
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
    if (!tripCorner && walkPreview.length>1) {
      g.save();
      g.beginPath();
      for (const point of walkPreview) g.lineTo((point.x-l.x+30)*16+8,(point.y-l.y+16)*16+36);
      g.lineJoin='round';
      g.lineWidth=6;
      g.strokeStyle='#123c46';
      g.stroke();
      g.lineWidth=3;
      g.strokeStyle='#fff19b';
      g.setLineDash([6,4]);
      g.stroke();
      g.restore();
    }
    if (tripCorner && selected) {
      g.save();
      g.strokeStyle = '#ffe172';
      g.lineWidth = 3;
      g.strokeRect((Math.min(tripCorner.x,selected.x)-l.x+30)*16,(Math.min(tripCorner.y,selected.y)-l.y+16)*16+28,
        (Math.abs(selected.x-tripCorner.x)+1)*16,(Math.abs(selected.y-tripCorner.y)+1)*16);
      g.restore();
    }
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
