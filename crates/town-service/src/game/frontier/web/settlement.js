async function home(p) {
  const s = state,
    h = s.home,
    me = s.resident_id,
    { permits } = await api("game/village"),
    box = section(
      p,
      h
        ? `家园 ${h.level} 级 · ${h.size} × ${h.size} · 门口 ${h.door_x}, ${h.door_y}`
        : "建造家园 · 40 木材、20 石材",
    );
  function permission(cx, cy, size, door_x, purpose) {
    const x1 = cx - size / 2,
      y1 = cy - size / 2,
      area = { purpose, x1, y1, x2: x1 + size - 1, y2: y1 + size - 1, door_x };
    const match = permits.find(
      (i) =>
        i.applicant === me &&
        Object.entries(area).every(([k, v]) => i[k] === v),
    );
    return { area, match };
  }
  if (!h) {
    const point = selected || s.location;
    fields(box, "查看建房选项", { cx: point.x, cy: point.y }, ({ cx, cy }) => {
      const { area, match } = permission(cx, cy, 6, cx, "build"),
        a = line(
          box,
          `中心 ${cx}, ${cy} · ${match?.approved ? "已获许可" : "村内需先获许可"}`,
        );
      if (!match) action(a, "申请村内许可", "village.permit.request", area);
      action(a, "确认建房", "home.build", {
        cx,
        cy,
        ...(match?.approved ? { permit_id: match.id } : {}),
      });
    });
  } else {
    if (h.construction)
      info(
        box,
        "扩建工程 · " + date(h.construction.finish_at_ms),
        h.construction,
      );
    else if (h.level < 16)
      fields(box, "预览扩建", { 向左: 1, 向上: 1 }, async (q) => {
        const args = { expand_left: q.向左, expand_up: q.向上 },
          v = await api("game/home/expansion?" + new URLSearchParams(args)),
          a = info(
            box,
            `${v.size} × ${v.size} · ${v.cost.wood} 木 ${v.cost.stone} 石 ${v.cost.coins} 鲸币 · ${v.base_hours} 人时`,
            v,
          );
        a.open = true;
        if (!v.feasible) return;
        const { area, match } = permission(
          v.cx,
          v.cy,
          v.size,
          v.door_x,
          "expand",
        );
        if (v.permit_required && !match?.approved)
          action(a, "申请村内扩建许可", "village.permit.request", area);
        else
          action(
            a,
            "确认扩建",
            "home.expand",
            { ...args, ...(match?.approved ? { permit_id: match.id } : {}) },
            v.revision,
          );
      });
    gallery(p, h);
  }
  const r = await api("game/home/rentals"),
    a = section(p, "租住与续租"),
    o = r.own_offer,
    d = r.door_offer;
  if (h)
    fields(
      a,
      "更新出租报价",
      {
        日租: o?.daily ?? 10,
        最长天数: o?.max_days ?? 7,
        enabled: { yes: "挂牌", no: "下架" },
      },
      (q) =>
        act("rental.offer", {
          daily: q.日租,
          max_days: q.最长天数,
          enabled: q.enabled === "yes",
        }),
    );
  if (d)
    fields(
      line(
        a,
        `当前门口 · ${d.daily} 鲸币/日 · 已租 ${d.occupied}/${d.capacity}`,
      ),
      "预付签约",
      { 天数: 1 },
      (q) =>
        act("rental.sign", {
          owner: d.owner,
          version: d.version,
          days: q.天数,
        }),
    );
  else line(a, "到其他住户家门口可查看其出租报价。");
  for (const i of r.contracts) {
    const b = line(
      a,
      `${i.owner} → ${i.tenant} · ${i.daily} 鲸币/日 · ${date(i.end_ms)} ${i.closed_ms ? "已结束" : ""}`,
    );
    if (i.closed_ms || i.predecessor || i.end_ms < now()) continue;
    if (i.tenant === me) {
      const bound = s.residence?.owner === i.owner;
      action(b, bound ? "解除绑定" : "绑定回家", "rental.bind", {
        bound: !bound,
      });
      if (r.renewal_offer)
        fields(
          b,
          `申请续租 · ${r.renewal_offer.daily} 鲸币/日`,
          { 天数: 1 },
          (q) =>
            act("rental.renew", {
              id: i.id,
              version: r.renewal_offer.version,
              days: q.天数,
            }),
        );
    }
    const pending = r.renewal_requests.find((x) => x.rental === i.id);
    if (pending && i.owner === me)
      action(b, "确认续租 " + pending.days + " 天", "rental.confirm", {
        id: i.id,
        request_id: pending.id,
      });
    button(
      b,
      "结束租约",
      () =>
        confirm("确定现在结算并结束租约？") && act("rental.end", { id: i.id }),
    );
  }
}
function vote(p, type, id) {
  for (const approve of [true, false])
    action(p, approve ? "同意" : "拒绝", type, { id, approve });
}
async function village(p) {
  const data = await api("game/village"),
    v = data.village,
    me = state.resident_id,
    mayor = v?.mayor === me,
    point = selected || state.location;
  const b = section(
    p,
    v
      ? `${v.name} · ${v.level} 级 · ${v.size} × ${v.size} · ${v.population} 人`
      : "发起建村 · 三人相距中心 20 格内，合计 3000 鲸币",
  );
  if (!v)
    fields(
      b,
      "创建提案",
      {
        name: "村庄名称",
        本人出资: 1000,
        second: "第二位居民 ID",
        出资二: 1000,
        third: "第三位居民 ID",
        出资三: 1000,
      },
      (a) =>
        act("village.propose", {
          name: a.name,
          founders: {
            [me]: a.本人出资,
            [a.second]: a.出资二,
            [a.third]: a.出资三,
          },
        }),
    );
  for (const q of data.proposals) {
    const a = line(
      b,
      `${q.name} · ${q.x}, ${q.y} · 出资 ${q.contribution} · ${q.status} · 待签 ${q.pending} · ${date(q.expires_at)}`,
    );
    if (q.status === "pending") {
      vote(a, "village.vote", q.id);
      if (q.founder === me) {
        action(a, "撤销", "village.cancel", { id: q.id });
        action(
          a,
          "提交",
          "village." + (q.upgrade_village ? "upgrade." : "") + "commit",
          { id: q.id },
        );
      }
    }
  }
  for (const q of data.permits) {
    const a = line(
      b,
      `${q.applicant} · ${q.purpose === "build" ? "建房" : "扩建"} · (${q.x1},${q.y1}) 至 (${q.x2},${q.y2}) · ${q.approved ? "已批准" : "未批准"}`,
    );
    if (mayor && !q.approved) vote(a, "village.permit.review", q.id);
  }
  if (!v) return;
  info(b, "村库与维护", v.treasury);
  fields(b, "捐助村库", { 鲸币: 15 }, (a) =>
    act("village.donate", { amount: a.鲸币 }),
  );
  if (mayor) action(b, "发起村庄升级", "village.upgrade.propose");
  const f = section(p, "公共工程");
  info(f, "专项库存与集市", v.market);
  info(f, "公共设施与公告", v.facilities);
  fields(
    f,
    "捐建材",
    { item: { wood: "木材", stone: "石材" }, 数量: 10 },
    (a) => act("village.market.donate", { item: a.item, quantity: a.数量 }),
  );
  for (const [kind, t] of Object.entries({
    market: "集市",
    plaza: "广场",
    meeting: "会议室",
    granary: "谷仓",
  })) {
    const r = line(f, t);
    action(r, "现场帮工", "village.project.assist", { kind });
    if (!mayor) continue;
    const prefix = kind === "market" ? "village.market." : "village.facility.",
      args = kind === "market" ? {} : { kind };
    fields(r, "在左上角坐标建造", { x: point.x, y: point.y }, (a) =>
      act(prefix + "build", { ...args, ...a }),
    );
    action(r, "原址升级", prefix + "upgrade", args);
  }
  const m = section(p, "村务会议");
  if (mayor)
    fields(m, "发布公告", { title: "公告标题", body: "内容" }, (a) =>
      act("village.facility.announce", a),
    );
  fields(m, "发起表决", { title: "议题", body: "详情", 小时: 24 }, (a) =>
    act("village.meeting.propose", {
      title: a.title,
      body: a.body,
      hours: a.小时,
    }),
  );
  for (const i of v.motions || []) {
    const r = info(
      m,
      `${i.title} · 赞成 ${i.yes} · 反对 ${i.no} · 截止 ${date(i.closes_at)}`,
      i,
    );
    if (i.status === "open") {
      if (i.eligible && i.my_vote == null)
        vote(r, "village.meeting.vote", i.id);
      if (!i.yes && !i.no && (mayor || i.author === me))
        action(r, "撤销", "village.meeting.cancel", { id: i.id });
    }
  }
  const t = section(p, "广场传送 · " + v.travel.mode);
  if (mayor) {
    fields(
      t,
      "设置访问权限",
      { mode: { members: "仅村民", public: "公开", invite: "邀请" } },
      (a) => act("village.travel.configure", a),
    );
    fields(
      t,
      "更新访客",
      { resident: "居民 ID", op: { yes: "邀请", no: "移除" } },
      (a) =>
        act("village.travel.invite", {
          resident: a.resident,
          allowed: a.op === "yes",
        }),
    );
  }
  const g = section(p, "公共谷仓");
  if (mayor)
    fields(
      g,
      "设置剩余额度",
      { resident: "居民 ID", item: "物品编号，例如 crop:0", 数量: 1 },
      (a) =>
        act("village.granary.grant", {
          resident: a.resident,
          item: a.item,
          quantity: a.数量,
        }),
    );
  if (!v.granary) return line(g, "到本村谷仓内查看库存。");
  info(g, "可用额度", v.granary.allowances);
  if (state.inventory.length)
    fields(g, "存入", { batch_id: bag(), 数量: 1 }, (a) =>
      act("village.granary.deposit", {
        batch_id: a.batch_id,
        quantity: a.数量,
      }),
    );
  for (const i of v.granary.stock)
    fields(
      line(g, `${nameOf(i.item)} × ${i.remaining} · ${date(i.expires_at)}`),
      "领出",
      { 数量: 1 },
      (a) =>
        act("village.granary.withdraw", { batch_id: i.id, quantity: a.数量 }),
    );
}
