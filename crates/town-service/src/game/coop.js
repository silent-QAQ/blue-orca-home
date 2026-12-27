(() => {
  const root = document.createElement("details");
  root.innerHTML = `<summary>好友协作 · 农田代收与家园设计</summary>
 <section><form><select required aria-label="委托好友"></select>
 <select aria-label="委托事项"><option value="farm">仅代收 · 收成归我</option><option value="3">设计外观</option><option value="-1">设计地下层</option><option value="0">设计地面层</option><option value="1">设计一楼</option><option value="2">设计二楼</option></select>
 <select aria-label="有效时间"><option value="60">1 小时</option><option value="1440">1 天</option><option value="10080">7 天</option></select>
 <button class="primary">授权</button></form><small>代收人需走到作物旁。设计稿只在屋主验收后生效，过期或解除好友后自动失效。</small><div id="jobs"></div></section>`;
  $("tabs").after(root);
  const form = root.querySelector("form"),
    [who, scope, duration] = form.querySelectorAll("select"),
    jobs = $("jobs");
  let request = 0;
  const scopeName = (l) =>
    [...scope.options].find(
      (o) => o.value === (l === null ? "farm" : String(l)),
    )?.text;
  async function run(other, op, props) {
    if (await act({ type: "cooperate", task: { other, op, ...props } }))
      await load();
  }
  form.onsubmit = (e) => {
    e.preventDefault();
    run(who.value, "grant", {
      layer: scope.value === "farm" ? null : +scope.value,
      minutes: +duration.value,
    });
  };
  function display(job) {
    const owner = job.owner === s.id,
      other = owner ? job.helper : job.owner;
    const el = line(
      jobs,
      `${owner ? "委托给 " + job.helper_name : job.owner_name + " 委托给我"} · ${scopeName(job.layer)} · ${new Date(job.expires * 1000).toLocaleString()} 到期`,
    );
    const send = (op, props = {}) => run(other, op, { id: job.id, ...props });
    button(el, owner ? "撤销" : "退回", () =>
      send(owner ? "revoke" : "decline"),
    );
    if (job.layer === null) {
      line(el, `地皮 ${job.ox}, ${job.oy} · 已代收 ${job.collected} 批`);
      if (!owner)
        for (const [key, f] of Object.entries(job.fields || {})) {
          if (!f.plant) continue;
          const [x, y] = key.split(",").map(Number),
            { crop, ready } = f.plant;
          button(el, `代收 ${s.crops[crop].name} (${key})`, () =>
            send("collect", { x, y, ready }),
          );
        }
      return;
    }
    const n = job.layer === 3 ? 16 : 32,
      editable = !owner && job.state === "open";
    const original = job.original || Array(n * n).fill(0),
      cells = (job.proposal || original).slice();
    const cv = document.createElement("canvas");
    cv.width = cv.height = n;
    cv.style.cssText =
      "display:block;image-rendering:pixelated;width:min(100%,320px);margin:8px 0;touch-action:none";
    const pen = cv.getContext("2d");
    const render = (data) =>
      data.forEach((v, i) => {
        pen.fillStyle = inks[v];
        pen.fillRect(i % n, Math.floor(i / n), 1, 1);
      });
    line(
      el,
      job.proposal
        ? "待验收稿 · 原版 v" + job.revision
        : editable
          ? "在下方画布绘制并提交"
          : "等待好友提交 · 原版 v" + job.revision,
    );
    el.append(cv);
    render(cells);
    if (editable) {
      let color = 3;
      const palette = document.createElement("div");
      palette.className = "row";
      el.append(palette);
      inks.forEach((v, i) => {
        const b = button(palette, "", () => {
          color = i;
          for (const a of palette.children)
            a.style.outline = a === b ? "2px solid #e59535" : "";
        });
        b.title = i ? "颜色 " + i : "擦除";
        b.style.cssText = `width:28px;height:28px;background:${v}`;
        if (i === 3) b.style.outline = "2px solid #e59535";
      });
      const brush = (e) => {
        const r = cv.getBoundingClientRect(),
          x = Math.floor(((e.clientX - r.left) * n) / r.width),
          y = Math.floor(((e.clientY - r.top) * n) / r.height);
        if (x >= 0 && x < n && y >= 0 && y < n) {
          cells[y * n + x] = color;
          render(cells);
        }
      };
      cv.onpointerdown = (e) => {
        cv.setPointerCapture(e.pointerId);
        brush(e);
      };
      cv.onpointermove = (e) => {
        if (cv.hasPointerCapture(e.pointerId)) brush(e);
      };
      button(el, "恢复原稿", () => {
        cells.splice(0, cells.length, ...original);
        render(cells);
      });
      button(el, "提交设计稿", () => send("submit", { cells }));
    } else if (job.proposal) {
      const approve = owner
        ? button(el, "验收并发布", () => send("approve"))
        : null;
      let preview = true;
      const toggle = button(el, "查看原版", () => {
        preview = !preview;
        render(preview ? cells : original);
        toggle.textContent = preview ? "查看原版" : "查看设计稿";
        if (approve) approve.disabled = !preview;
      });
    }
  }
  async function load() {
    if (!s || !root.open) return;
    const n = ++request;
    try {
      const data = await api("coop");
      if (n !== request || !s) return;
      who.replaceChildren(
        new Option(data.friends.length ? "选择好友" : "请先添加好友", ""),
        ...data.friends.map(
          (f) => new Option(f.name + " · " + f.id.slice(-6), f.id),
        ),
      );
      jobs.replaceChildren();
      data.items.forEach(display);
      if (!data.items.length) jobs.textContent = "暂无进行中的委托";
    } catch (e) {
      notice(e.message);
    }
  }
  button(root.querySelector("section"), "刷新委托（清除未提交的笔画）", load);
  root.ontoggle = () => {
    if (root.open) load();
  };
  new MutationObserver(() => {
    if ($("play").hidden) {
      request++;
      root.open = false;
      jobs.replaceChildren();
      who.replaceChildren();
    }
  }).observe($("play"), { attributes: true, attributeFilter: ["hidden"] });
})();
