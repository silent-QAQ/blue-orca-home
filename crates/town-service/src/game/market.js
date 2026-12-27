"use strict";
(() => {
  const root = document.createElement("details");
  root.innerHTML = `<summary>作物市场 · 一口价与拍卖</summary><section>
    <form><select aria-label="选择作物" required></select>
    <select aria-label="交易方式"><option value="buy">一口价</option><option value="bid">拍卖</option></select>
    <input type="number" required min="1" max="1000000000" placeholder="售价或起拍价">
    <input type="number" required min="1" max="1440" value="10" aria-label="挂牌分钟">分钟
    <button class="primary">挂牌</button></form><small></small>
    <div class="row"></div><div class="orders"></div></section>`;
  $("tabs").after(root);
  const form = root.querySelector("form");
  const [batch, mode, price, duration] = form.elements;
  const box = root.querySelector(".orders"), controls = root.querySelector(".row");
  let before, version = 0;
  const date = t => new Date(t * 1000).toLocaleString();
  const crop = t => s.crops[t.crop].name;
  async function trade(order) {
    if (await act({type:"market", order})) {
      before = undefined;
      await load();
    }
  }
  form.onsubmit = e => {
    e.preventDefault();
    trade({op:"list", batch:batch.value, auction:mode.value==="bid",
      price:+price.value, seconds:+duration.value*60});
  };
  button(controls,"刷新市场",()=>{before=undefined;load()});
  async function load() {
    if (!s || !root.open) return;
    const n=++version;
    try {
      const v=await api("market"+(before?`?before=${before}`:""));
      if(n!==version || !s) return;
      const last=batch.value;
      batch.replaceChildren(new Option("选择仓库作物",""),...s.farm.bag.map(b=>
        new Option(`${crop(b)} · ${date(b.expires)} 到期`,b.id)));
      if(s.farm.bag.some(b=>b.id===last))batch.value=last;
      root.querySelector("small").textContent=`新单手续费 ${v.fee_bp/100}%（四舍五入到鲸币）。出价会冻结全额，成交或撤单后请及时领取，保鲜期不延长。`;
      box.replaceChildren();
      for(const d of v.deliveries){
        const el=line(box,`待领取 · ${crop(d)} · ${date(d.expires)} 前领取`);
        button(el,"领取",()=>trade({op:"claim",id:d.id}));
      }
      if(!v.items.length)line(box,"本页暂无在售作物");
      for(const item of v.items){
        const {id,seller,auction,price,bidder}=item;
        const el=line(box,`#${id} ${item.name} · ${crop(item)} · ${auction?"拍卖":"一口价"} ${price} 鲸币 · ${date(item.deadline)} 截止 · ${date(item.expires)} 过期`);
        if(seller===s.id){
          if(!bidder)button(el,"撤单",()=>trade({op:"cancel",id}));
          else el.append(" · 已有出价");
        }else if(bidder===s.id)el.append(" · 你当前领先");
        else if(auction){
          const offer=document.createElement("input");
          offer.type="number";offer.min=offer.value=String(price+(bidder?1:0));
          offer.max="1000000000";offer.required=true;el.append(offer);
          button(el,"出价并冻结",()=>{if(offer.reportValidity())trade({op:"bid",id,price:+offer.value})});
        }else button(el,`支付 ${price} 鲸币`,()=>trade({op:"buy",id,price}));
      }
      if(v.items.length===50)button(box,"下一页",()=>{before=v.items.at(-1).id;load()});
      const names={open:"进行中",sold:"已成交",returned:"已退回",spoiled:"已过期"};
      if(v.mine.length)line(box,"我的近期订单");
      for(const m of v.mine)line(box,`#${m.id} ${crop(m)} · ${m.price} 鲸币 · ${names[m.state]}${m.leading&&m.state==="open"?"（冻结中）":""}`);
    }catch(e){notice(e.message)}
  }
  root.ontoggle=()=>{if(root.open)load()};
  new MutationObserver(()=>{
    if($("play").hidden){version++;before=undefined;root.open=false;box.replaceChildren();batch.replaceChildren();form.reset()}
  }).observe($("play"),{attributes:true,attributeFilter:["hidden"]});
})();
