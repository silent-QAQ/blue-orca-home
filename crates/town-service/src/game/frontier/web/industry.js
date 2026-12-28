async function inventory(p) {
  const s = state,
    b = section(p, `背包 ${s.inventory.length} / ${s.inventory_capacity} 批`);
  if (s.vehicle)
    action(line(b, "载具 · " + nameOf(s.vehicle.item)), "收回", "vehicle.pack");
  if (s.food_effect)
    line(
      b,
      `增益 ${nameOf(s.food_effect.item)} · ${date(s.food_effect.expires_at)} 到期`,
    );
  for (const i of s.inventory) {
    const r = line(
      b,
      `${nameOf(i.item)} × ${i.quantity} · ${date(i.expires_at)}`,
    );
    if (["bread", "fisher_meal", "pumpkin_soup"].includes(i.item))
      action(r, "食用", "food.eat", { batch_id: i.id });
    if (!s.vehicle && ["rune_ferry", "levitating_cart"].includes(i.item))
      action(r, "启用", "vehicle.mount", { item: i.item });
  }
  const a = section(p, "职业与田地");
  for (const [k, v] of Object.entries(s.skills))
    line(a, `${nameOf(k)} · 等级 ${v.level} · 经验 ${v.xp}`);
  info(a, "田地生长与近期变化", [s.fields, s.farm_events]);
  info(a, "作物目录", catalog.crops);
  const tasks = section(p, "待办事项");
  for (const t of (await api("game/tasks")).tasks) {
    const r = info(
      tasks,
      `${t.kind} · ${nameOf(t.item || "")} ${t.venue_id || ""}`,
      t,
    );
    if (t.next_action)
      action(
        r,
        "执行 " + t.next_action.type,
        t.next_action.type,
        t.next_action.args,
      );
  }
}
async function market(p) {
  const l = state.location,
    venue_id = l.tower_id || l.market_venue_id;
  if (!venue_id) return line(p, "请到传送塔或村庄集市内交易。");
  if (l.tower_id) {
    const m = await api("game/market"),
      b = section(
        p,
        `官方收购 · ${m.market_day} · 剩余额度 ${m.remaining}/${m.daily_cap}`,
      );
    line(
      b,
      m.prices
        .map(
          (i) =>
            `${nameOf(i.item)} × ${i.group_size}：${i.price}${i.doubled ? "（双倍）" : ""}`,
        )
        .join("　"),
    );
    for (const i of m.previews)
      if (i.quantity)
        fields(
          line(b, `${nameOf(i.item)} · 全卖 ${i.income} 鲸币`),
          "出售",
          { 数量: i.quantity },
          (a) =>
            act(
              "market.sell",
              {
                batch_id: i.batch_id,
                quantity: a.数量,
                market_day: m.market_day,
              },
              m.revision,
            ),
        );
  }
  const path = "game/market/venues/" + esc(venue_id),
    m = await api(path),
    tower = m.kind !== "village",
    b = section(
      p,
      `${tower ? "塔柜台" : "村庄集市"} · 手续费 ${m.fee_bp / 100}%`,
    ),
    rent = { venue_id, rent_coins: m.rent_coins };
  if (tower) {
    action(
      line(
        b,
        `已租 ${m.active_slots}/${m.slot_limit} · ${m.rent_coins} 鲸币 / ${m.rent_hours} 小时`,
      ),
      "租柜台",
      "market.rent",
      rent,
    );
    for (const i of m.slots)
      action(line(b, `租至 ${date(i.expires_at)}`), "续租", "market.renew", {
        ...rent,
        slot_id: i.slot_id,
      });
  } else
    line(
      b,
      `${m.stall_capacity} 摊位 · ${m.paused ? "暂停挂牌" : m.member ? "可挂牌" : "访客"}`,
    );
  const free = (m.slots || []).filter(
    (i) => !m.commitments.occupied_slots.includes(i.slot_id),
  );
  if (m.commitments.leading_until_ms)
    line(
      b,
      "当前领先的最近一场拍卖截止于 " + date(m.commitments.leading_until_ms),
    );
  if (
    (tower
      ? free.length
      : m.member && !m.paused && !m.commitments.occupied_slots.length) &&
    state.inventory.length
  ) {
    const list = section(b, "挂牌 · 同一品种最多 20 批"),
      inputs = [];
    for (const [id, t] of Object.entries(bag())) {
      const r = bar(list);
      el(r, "span", t);
      inputs.push([id, field(r, "托管数量", "number", 0)]);
    }
    const slots = tower
      ? {
          slot_id: Object.fromEntries(
            free.map((i, n) => [
              i.slot_id,
              "空闲柜台 " + (n + 1) + " · " + date(i.expires_at),
            ]),
          ),
        }
      : {};
    fields(
      list,
      "确认挂牌",
      {
        ...slots,
        kind: { fixed: "一口价", auction: "拍卖" },
        总价: 10,
        分钟: 60,
      },
      ({ 总价, 分钟, ...args }) => {
        const lots = inputs
          .map(([batch_id, i]) => ({ batch_id, quantity: i.valueAsNumber }))
          .filter((i) => i.quantity > 0);
        if (!lots.length) throw Error("请填写托管数量");
        return act(
          "market.list",
          {
            ...args,
            venue_id,
            lots,
            price: 总价,
            ends_at_ms: Math.floor(now() + 分钟 * 60000),
            fee_bp: m.fee_bp,
          },
          m.revision,
        );
      },
    );
  }
  async function orders(box, v) {
    for (const o of v.orders) {
      const r = line(
          box,
          `${nameOf(o.item)} × ${o.quantity} · ${o.highest_bid || o.price} 鲸币 · 截止 ${date(o.ends_at_ms)} ${o.leading ? "当前领先" : o.has_bid ? "已被超价" : ""}`,
        ),
        a = { venue_id, order_id: o.order_id, order_version: o.order_version };
      if (o.seller_id === state.resident_id) {
        if (!o.highest_bid) action(r, "撤单", "market.cancel", a);
      } else if (o.kind === "fixed")
        action(r, "购买", "market.buy", { ...a, max_coins: o.price });
      else if (o.min_bid)
        fields(r, "竞价冻结", { 报价: o.min_bid }, (q) =>
          act("market.bid", { ...a, amount: q.报价 }),
        );
    }
    if (v.next_after)
      button(box, "后续订单", async () =>
        orders(box, await api(path + "?after=" + esc(v.next_after))),
      );
  }
  async function claims(box, v) {
    for (const c of v.claims)
      for (const lot of c.lots)
        fields(
          line(box, `${nameOf(c.item)} · ${date(lot.expires_at)}`),
          "领取",
          { 数量: lot.quantity },
          (q) =>
            act("market.claim", {
              venue_id,
              order_id: c.order_id,
              batch_id: lot.batch_id,
              quantity: q.数量,
            }),
        );
    if (v.next_claim_after)
      button(box, "更多待领", async () =>
        claims(
          box,
          await api(path + "?claim_after=" + esc(v.next_claim_after)),
        ),
      );
  }
  await orders(section(p, "在售订单"), m);
  await claims(section(p, "领取货物"), m);
}
async function industry(p) {
  const proc = await api("game/processing"),
    prod = await api("game/production"),
    co = await api("game/commissions"),
    venue_id = proc.venue_id;
  const b = section(p, "工作台 · " + (venue_id || "请到传送塔或村庄集市"));
  for (const [kind, data] of [
    ["processing", proc],
    ["production", prod],
  ])
    for (const j of data.jobs) {
      const r = line(
        b,
        `${nameOf(j.item || j.output_item)} · ${j.venue_id} · ${date(j.finishes_at)}`,
      );
      if (j.status === "ready" && j.venue_id === venue_id)
        action(r, "领取成品", kind + ".claim", { venue_id, job_id: j.id });
    }
  const options = {};
  for (const r of proc.recipes) {
    options["r:" + r.item] = nameOf(r.item);
    const a = info(b, nameOf(r.item) + " · " + nameOf(r.profession), r);
    if (venue_id)
      action(a, "开始制作", "processing.start", { venue_id, recipe: r.item });
  }
  const plans = section(p, "多工序计划");
  for (const r of prod.plans) {
    options["p:" + r.id] = r.title;
    const a = info(plans, r.title, r.steps);
    fields(a, "预览材料和工时", { 批数: 1 }, async (q) => {
      const args = { venue_id, plan_id: r.id, runs: q.批数 },
        v = await api(`game/production/preview/${esc(r.id)}/${args.runs}`),
        d = info(a, "生产预览", v);
      d.open = true;
      if (venue_id) action(d, "按此计划生产", "production.start", args);
    });
  }
  const c = section(
    p,
    `代工 · 已收入 ${co.income.earned} · 预留 ${co.income.reserved} · 上限 ${co.income.cap}`,
  );
  if (venue_id)
    fields(
      c,
      "托管并发布",
      { recipe: options, 批数: 1, 工费: 10, 期限小时: 12 },
      (a) =>
        act("commission.publish", {
          venue_id,
          [a.recipe.startsWith("r:") ? "recipe" : "plan_id"]: a.recipe.slice(2),
          runs: a.批数,
          fee: a.工费,
          deadline_seconds: a.期限小时 * 3600,
        }),
    );
  for (const o of [...co.available, ...co.mine]) {
    const r = line(
      c,
      `${nameOf(o.plan_id || o.recipe)} × ${o.runs} · 工费 ${o.fee} · ${o.status || "可承接"} · ${o.venue_id || venue_id} · ${date(o.deadline)}`,
    );
    if (!o.status) action(r, "接单", "commission.accept", { id: o.id });
    else if (o.owner === state.resident_id && o.venue_id === venue_id) {
      if (o.status === "open")
        action(r, "撤回", "commission.cancel", { id: o.id });
      if (["done", "refunded"].includes(o.status) && !o.claimed_at)
        action(r, "领取", "commission.claim", { id: o.id });
    }
  }
  const live = await api("game/livestock"),
    a = section(p, "养殖 · 自宅门口操作");
  for (const f of live.catalog) {
    const kind = f.kind,
      h = live.facilities.find((i) => i.kind === kind),
      r = info(a, nameOf(kind) + " · " + (h?.status || "未建造"), {
        ...f,
        ...h,
      });
    if (!h) action(r, "建造", "livestock.build", { kind });
    else if (h.status === "ready")
      action(r, "领取", "livestock.claim", { kind, round_id: h.round_id });
    else if (h.status !== "running")
      action(r, "投料", "livestock.feed", { kind });
  }
}
