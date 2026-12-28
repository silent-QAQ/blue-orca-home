async function community(p) {
  const topics = {
    guild: "合作社",
    calendar: "活动日历",
    forum: "广场论坛",
    school: "师徒与声誉",
    daily: "小镇日报",
    council: "小镇议会",
    admin: "管理后台",
  };
  const labels = {
    pending: "待审核",
    active: "教学中",
    graduated: "已毕业",
    accepted: "已接受",
    declined: "已拒绝",
    owner: "社长",
    member: "社员",
    officer: "理事",
    open: "投票中",
    executed: "已执行",
    passed: "已通过",
    failed: "未通过",
    rejected: "已驳回",
    deposit: "存入",
    withdraw: "取出",
    expired: "过期",
    fund: "捐款",
    payout: "拨款",
    contribute: "任务贡献",
    publish: "发布帖子",
    comment: "回复帖子",
    graduate: "毕业",
    found: "成立合作社",
    propose: "发起提案",
    discuss: "参与讨论",
  };
  const title = (k) => labels[k] || k;
  const settings = {
    market_fee_bp: "手续费（基点）",
    starter: "安家补贴",
    daily_cap: "每日收购上限",
    graduation: "毕业奖励",
  };
  const nav = bar(p),
    box = el(p, "div"),
    council = await api("community/council");
  const s = {
    id: state.resident_id,
    admin: council.admin,
    crops: catalog.crops,
    farm: { bag: state.inventory.filter((b) => b.item.startsWith("crop:")) },
  };
  let tab = "daily",
    version = 0,
    query = "";
  const seconds = () => now() / 1000;
  async function run({ op, ...args }) {
    const prefix = [
      "world",
      "suspend",
      "configure",
      "moderate",
      "resolve",
      "review",
      "crop",
    ].includes(op)
      ? "admin."
      : "community.";
    await act(prefix + op, args, state.revision, false);
    if (!p.isConnected) return;
    const fresh = await api("game/state");
    if (!p.isConnected) return;
    state = fresh;
    status();
    s.farm.bag = state.inventory.filter((b) => b.item.startsWith("crop:"));
    await load();
  }
  function action(parent, name, op, args = {}) {
    return button(parent, name, () => run({ op, ...args }));
  }
  function form(parent, label, op, fields) {
    const f = document.createElement("form");
    parent.append(f);
    const getters = {};
    for (const [key, spec] of Object.entries(fields)) {
      if (typeof spec === "number") {
        getters[key] = () => spec;
        continue;
      }
      const select = typeof spec === "object",
        el = document.createElement(select ? "select" : "input");
      if (select)
        for (const [v, t] of Object.entries(spec)) el.append(new Option(t, v));
      else {
        el.placeholder = spec.replace(/^#/, "");
        el.type = spec.startsWith("#")
          ? "number"
          : spec === "开始时间"
            ? "datetime-local"
            : "text";
      }
      el.setAttribute("aria-label", select ? key : el.placeholder);
      el.required = true;
      f.append(el);
      getters[key] = () =>
        el.type === "number" || key === "crop"
          ? +el.value
          : key === "starts"
            ? Math.floor(new Date(el.value).getTime() / 1000)
            : key === "enable"
              ? el.value === "true"
              : el.value;
    }
    const submit = document.createElement("button");
    submit.textContent = label;
    submit.className = "primary";
    f.append(submit);
    f.onsubmit = (e) => {
      e.preventDefault();
      guard(
        () =>
          run({
            op,
            ...Object.fromEntries(
              Object.entries(getters).map(([k, get]) => [k, get()]),
            ),
          }),
        submit,
      );
    };
  }
  function decision(el, op, args) {
    for (const accept of [true, false])
      action(el, accept ? "同意" : "拒绝", op, { ...args, accept });
  }
  async function load() {
    if (!p.isConnected) return;
    const n = ++version;
    {
      const v = await api(
        tab === "admin" ? "admin" + query : "community/" + tab,
      );
      const friends = ["calendar", "school"].includes(tab)
        ? Object.fromEntries(
            (await api("social?channel=hall")).members
              .filter((i) => i.status === "friend")
              .map((p) => [p.id, p.name]),
          )
        : {};
      if (n !== version || !s) return;
      nav.replaceChildren();
      box.replaceChildren();
      for (const [k, t] of Object.entries(topics))
        if (k !== "admin" || s.admin)
          button(nav, t, () => {
            tab = k;
            return load();
          }).classList.toggle("on", tab === k);
      button(nav, "刷新", load);
      const row = (t) => line(box, t),
        crop = (i) => nameOf("crop:" + i);
      if (tab === "guild") {
        if (!v.role) {
          form(box, "创办合作社", "found", { name: "合作社名称" });
          for (const g of v.groups || [])
            action(row(g.name), "申请加入", "apply", { id: g.id });
        } else {
          const g = v.detail,
            manage = ["owner", "officer"].includes(v.role);
          if (v.role !== "owner")
            action(
              row(title(v.role)),
              v.role === "pending" ? "撤回申请" : "退出合作社",
              "leave",
            );
          if (!g) return;
          row(`${g.name} · 公款 ${g.funds} 鲸币`);
          const members = {};
          for (const m of g.members) {
            const el = row(`${m.name} · ${title(m.role)}`),
              other = m.id;
            if (m.role === "pending" && manage)
              decision(el, "admit", { other });
            else {
              members[other] = m.name;
              if (v.role === "owner" && other !== s.id)
                action(
                  el,
                  m.role === "member" ? "任命理事" : "转为社员",
                  "officer",
                  { other, enable: m.role === "member" },
                );
            }
          }
          form(box, "捐款", "fund", { amount: "#鲸币" });
          if (v.role === "owner")
            form(box, "拨款", "payout", { other: members, amount: "#鲸币" });
          const bag = Object.fromEntries(
            s.farm.bag.map((b) => [
              b.id,
              nameOf(b.item) + " × " + b.quantity + " · " + date(b.expires_at),
            ]),
          );
          if (s.farm.bag.length)
            form(box, "存入公共仓库", "deposit", { batch: bag });
          for (const b of g.stock || []) {
            const el = row(
              `公仓 · ${b.venue_id} · ${nameOf(b.item)} × ${b.quantity} · ${date(b.expires_at)} 到期`,
            );
            if (manage) action(el, "取出", "withdraw", { batch: b.batch });
          }
          if (manage)
            form(box, "发起集体任务", "goal", {
              crop: Object.fromEntries(s.crops.map((c) => [c.id, c.name])),
              count: "#目标批数",
            });
          for (const t of g.goals || []) {
            const el = row(`${crop(t.crop)} · ${t.done}/${t.needed}`);
            if (t.done < t.needed && s.farm.bag.length)
              form(el, "消耗并贡献", "contribute", { id: t.id, batch: bag });
          }
          for (const j of g.journal || [])
            row(
              `${j.name || "系统"} · ${title(j.op)} ${j.item ? crop(j.item.crop) : j.delta} · 余 ${j.balance}`,
            );
        }
      } else if (tab === "calendar") {
        if (Object.keys(friends).length)
          form(box, "邀请好友", "invite", {
            other: friends,
            title: "活动名称",
            starts: "开始时间",
          });
        else row("先添加好友，再发起邀约。");
        for (const m of v.items || []) {
          const el = row(
            `${date(m.starts)} · ${m.title} · ${m.name} · ${m.response === "pending" ? "待回应" : title(m.response)}`,
          );
          if (
            m.guest === s.id &&
            m.response === "pending" &&
            m.starts > seconds()
          )
            decision(el, "respond", { id: m.id });
        }
      } else if (tab === "forum") {
        form(box, "发布帖子", "publish", {
          category: { 交流: "交流", 攻略: "攻略", 交易: "交易", 活动: "活动" },
          text: "分享小镇见闻",
        });
        for (const p of v.items || []) {
          const el = row(`【${p.category}】${p.name} · ${p.body}`),
            id = p.id;
          action(el, `${p.liked ? "取消赞" : "赞"} ${p.likes}`, "like", { id });
          action(el, p.saved ? "取消收藏" : "收藏", "bookmark", { id });
          action(el, "举报", "flag", { id });
          for (const c of p.comments || [])
            action(line(el, `${c.name} · ${c.body}`), "举报", "flag", {
              id: c.id,
            });
          form(el, "回复", "comment", { id, text: "评论" });
        }
      } else if (tab === "school") {
        if (Object.keys(friends).length)
          form(box, "申请拜师", "request_mentor", { other: friends });
        for (const l of v.lessons || []) {
          const el = row(
              `${l.student === s.id ? "导师" : "学徒"} ${l.name} · ${title(l.state)} · ${l.harvested ? "✓" : "○"} 收获 → ${l.sold ? "✓" : "○"} 出售`,
            ),
            id = l.id;
          if (l.state === "pending" && l.mentor === s.id)
            decision(el, "teach", { id });
          if (l.sold && l.student === s.id && l.state === "active")
            action(el, "毕业", "graduate", { id });
          if (l.state !== "graduated") action(el, "解除", "dismiss", { id });
        }
        for (const p of v.rate || []) {
          const el = row(`悬赏评价 · ${p.body}`);
          for (let stars = 1; stars <= 5; stars++)
            action(el, stars + " 星", "rate", { id: p.id, stars });
        }
        row("声誉榜");
        (v.rank || []).forEach((p, i) =>
          row(`${i + 1}. ${p.name} · ${p.score} 分`),
        );
      } else if (tab === "daily") {
        row(`离线简报 · ${v.unread} 条通知`);
        for (const d of v.issues || [])
          if (d.summary.prices?.length)
            row(
              `${d.summary.price_day} 历史行情 · ` +
                d.summary.prices
                  .map(
                    (c) =>
                      `${nameOf(c.item)} × ${c.group_size}：${c.price}${c.doubled ? " 双倍" : ""}`,
                  )
                  .join(" / "),
            );
        for (const d of v.issues || [])
          row(
            `${d.day} · 未来一天 ${d.summary.upcoming} 场活动 · 昨日热点 ${(d.summary.hot || []).map((h) => title(h.kind) + " × " + h.n).join("、") || "暂无"}`,
          );
        for (const e of v.events || [])
          row(
            `${new Date(e.at).toLocaleString()} · ${e.name} ${title(e.kind)}`,
          );
      } else if (tab === "council") {
        form(box, "发起提案", "propose", {
          text: "提案内容",
          setting: {
            notice: "公示",
            open: "开放入镇（1 开 0 关）",
            ...settings,
          },
          value: "#目标值，公示填 0",
          seconds: "#投票秒数 60～604800",
        });
        for (const p of v.items || []) {
          const el = row(
              `${p.body} · ${settings[p.setting] || p.setting} ${p.val} · ${date(p.deadline)} · ${title(p.outcome)} · 赞成 ${p.yes} 反对 ${p.no}`,
            ),
            id = p.id;
          if (p.outcome === "open" && p.deadline > seconds()) {
            if (p.choice === null)
              for (const yes of [true, false])
                action(el, yes ? "赞成" : "反对", "vote", { id, yes });
            form(el, "参与讨论", "discuss", { id, text: "意见" });
          }
          for (const c of p.discussion || []) line(el, `${c.name} · ${c.body}`);
          if (v.admin && p.outcome === "pending")
            decision(el, "review", { id });
        }
      } else if (tab === "admin") {
        info(box, "经济配置", v.economy);
        for (const w of v.worlds || [])
          row(
            `${w.id} · ${w.name} · ${w.open_for_registration ? "开放" : "关闭"}`,
          );
        const filter = bar(box),
          world = field(filter, "世界编号"),
          search = field(filter, "居民搜索"),
          params = new URLSearchParams(query);
        world.value = params.get("world") || "";
        search.value = params.get("search") || "";
        function queryPage(after) {
          const q = new URLSearchParams();
          if (world.value) q.set("world", world.value);
          if (search.value) q.set("search", search.value);
          if (after) q.set("after", after);
          query = "?" + q;
          return load();
        }
        button(filter, "筛选居民", () => queryPage());
        if (v.next_after)
          button(filter, "下一页", () => queryPage(v.next_after));
        for (const c of v.crops || []) {
          const a = info(box, crop(c.id) + " · 版本 " + c.crop_version, c);
          fields(
            a,
            "保存作物",
            {
              种价: c.seed,
              秒数: c.seconds,
              收购价: c.price,
              保鲜秒数: c.shelf,
              wet: c.wet
                ? { wet: "水田", dry: "旱田" }
                : { dry: "旱田", wet: "水田" },
            },
            (q) =>
              run({
                op: "crop",
                id: c.id,
                crop_version: c.crop_version,
                seed: q.种价,
                seconds: q.秒数,
                price: q.收购价,
                shelf: q.保鲜秒数,
                wet: q.wet === "wet",
              }),
          );
        }
        form(box, "调整经济参数", "configure", {
          setting: {
            ...settings,
            tower_rent_coins: "柜台租金",
            single_limit: "单次上限",
            daily_limit: "每日上限",
            bounty_cap: "每日悬赏收入上限",
          },
          value: "#新值",
        });
        form(box, "保存世界", "world", {
          world: "世界编号",
          name: "世界名称",
          enable: { true: "开放注册", false: "关闭注册" },
        });
        for (const person of v.people || []) {
          if (world.value && world.value !== person.world_id) continue;
          if (
            search.value &&
            !`${person.id} ${person.display_name}`
              .toLowerCase()
              .includes(search.value.toLowerCase())
          )
            continue;
          const r = row(
            `${person.display_name} · ${person.id} · ${person.world_id}`,
          );
          if (person.id !== s.id)
            action(r, person.suspended ? "恢复" : "暂停", "suspend", {
              other: person.id,
              enable: !person.suspended,
            });
        }
        for (const [k, op] of [
          ["reports", "resolve"],
          ["flags", "moderate"],
        ])
          for (const r of v[k] || []) {
            const el = row("举报 · " + r.body);
            for (const hide of [true, false])
              action(el, hide ? "隐藏" : "保留", op, { id: r.id, hide });
          }
        for (const r of v.audit || [])
          row(`${r.at} · ${r.actor} · ${JSON.stringify(r.command)}`);
      }
    }
  }
  await load();
}
