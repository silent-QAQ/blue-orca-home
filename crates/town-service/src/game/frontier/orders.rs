use super::{
    Action, Game, Result, busy, conflict, invalid, market::require_order_venue, work::Actor,
};
use deadpool_postgres::Transaction;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

mod auction;

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    #[default]
    Fixed,
    Auction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    after: Option<Uuid>,
    claim_after: Option<Uuid>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(default)]
    kind: Kind,
    venue_id: String,
    slot_id: Option<Uuid>,
    lots: Vec<Lot>,
    price: i32,
    fee_bp: i32,
    ends_at_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lot {
    batch_id: String,
    quantity: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Buy {
    venue_id: String,
    order_id: Uuid,
    order_version: i32,
    max_coins: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bid {
    venue_id: String,
    order_id: Uuid,
    order_version: i32,
    amount: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    venue_id: String,
    order_id: Uuid,
    order_version: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    venue_id: String,
    order_id: Uuid,
    batch_id: String,
    quantity: i32,
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| invalid("订单参数无效"))
}

pub(super) async fn browse(
    tx: &Transaction<'_>,
    owner: &str,
    world: &str,
    venue: &str,
    page: Page,
    result: &mut Value,
) -> Result<()> {
    let limit = page.limit.unwrap_or(25);
    if !(1..=50).contains(&limit) {
        return Err(invalid("分页大小须在 1 到 50 之间"));
    }
    let fetch = limit + 1;
    let after = page.after.map(|v| v.to_string()).unwrap_or_default();
    let claim_after = page.claim_after.map(|v| v.to_string()).unwrap_or_default();
    let rows = tx.query(
        "SELECT jsonb_build_object('order_id',o.id,'order_version',o.version,'seller_id',o.seller,
            'kind',o.kind,'item',o.item,'price',o.price,'fee_coins',o.fee_coins,
            'highest_bid',o.highest_bid,'leading',coalesce(o.leader=$5,false),
            'has_bid',EXISTS(SELECT FROM frontier_market_bids b WHERE b.order_id=o.id AND b.bidder=$5),
            'min_bid',CASE WHEN o.kind='auction' AND coalesce(o.highest_bid,0)<1000000000
                THEN coalesce(o.highest_bid+1,o.price) END,
            'ends_at_ms',floor(extract(epoch FROM o.ends_at)*1000)::bigint,
            'lot_count',(SELECT count(*) FROM frontier_market_lots l WHERE l.order_id=o.id),
            'quantity',(SELECT sum(quantity) FROM frontier_market_lots l WHERE l.order_id=o.id),
            'earliest_expiry',(SELECT min(expires_at) FROM frontier_market_lots l WHERE l.order_id=o.id))
         FROM frontier_market_orders o WHERE o.world_id=$1 AND o.venue_id=$2
           AND o.status='active' AND o.ends_at>statement_timestamp() AND o.id>$3
         ORDER BY o.id LIMIT $4",
        &[&world,&venue,&after,&fetch,&owner],
    ).await.map_err(busy)?;
    let claims = tx.query(
        "SELECT jsonb_build_object('order_id',o.id,'item',o.item,'status',o.status,'lots',
            (SELECT jsonb_agg(jsonb_build_object('batch_id',l.batch_id,'quantity',l.quantity-l.claimed-l.spoiled,
                'expires_at',l.expires_at) ORDER BY l.expires_at NULLS LAST,l.batch_id)
             FROM frontier_market_lots l WHERE l.order_id=o.id AND l.quantity>l.claimed+l.spoiled
                 AND (l.expires_at IS NULL OR l.expires_at>statement_timestamp())))
         FROM frontier_market_orders o WHERE o.world_id=$1 AND o.venue_id=$2 AND o.status<>'active'
            AND coalesce(o.buyer,o.seller)=$3 AND o.id>$4
            AND EXISTS (SELECT FROM frontier_market_lots l WHERE l.order_id=o.id
                 AND l.quantity>l.claimed+l.spoiled AND (l.expires_at IS NULL OR l.expires_at>statement_timestamp()))
         ORDER BY o.id LIMIT $5",
        &[&world,&venue,&owner,&claim_after,&fetch],
    ).await.map_err(busy)?;
    for (rows, items, cursor) in [
        (rows, "orders", "next_after"),
        (claims, "claims", "next_claim_after"),
    ] {
        let mut values: Vec<Value> = rows.into_iter().map(|r| r.get(0)).collect();
        let more = values.len() > limit as usize;
        values.truncate(limit as usize);
        result[cursor] = if more {
            values
                .last()
                .map(|v| v["order_id"].clone())
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        result[items] = json!(values);
    }
    // Private commitments must not disappear when the public page changes.
    result["commitments"] = tx
        .query_one(
            "SELECT jsonb_build_object(
               'occupied_slots',coalesce(jsonb_agg(slot_id ORDER BY slot_id)
                   FILTER (WHERE seller=$3),'[]'::jsonb),
               'leading_until_ms',floor(extract(epoch FROM (min(ends_at)
                   FILTER (WHERE leader=$3)))*1000)::bigint)
             FROM frontier_market_orders
             WHERE world_id=$1 AND venue_id=$2 AND status='active'
               AND (seller=$3 OR leader=$3)",
            &[&world, &venue, &owner],
        )
        .await
        .map_err(busy)?
        .get(0);
    result["fee_bp"] = json!(
        tx.query_one("SELECT market_fee_bp FROM economy", &[])
            .await
            .map_err(busy)?
            .get::<_, i32>(0)
    );
    Ok(())
}

fn missing() -> super::ApiError {
    conflict("ORDER_UNAVAILABLE", "本场所没有该订单")
}

// The bid version must match both here and under the order lock, otherwise
// a new leader might be refunded without first locking their wallet in ID order.
pub(super) async fn counterparty(
    tx: &Transaction<'_>,
    buyer: &str,
    action: &Action,
) -> Result<Option<String>> {
    let (requested, order, version) = if action.kind == "market.bid" {
        let bid: Bid = parse(action.args.clone())?;
        (bid.venue_id, bid.order_id, Some(bid.order_version))
    } else {
        let buy: Buy = parse(action.args.clone())?;
        (buy.venue_id, buy.order_id, None)
    };
    let resident = tx
        .query_opt(
            "SELECT world_id,x,y,inside IS NULL,suspended FROM players WHERE id=$1",
            &[&buyer],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if resident.get::<_, bool>(4) {
        return Err(super::ApiError(
            axum::http::StatusCode::FORBIDDEN,
            "NO_PERMISSION",
            "居民已暂停操作".into(),
        ));
    }
    let world: String = resident.get(0);
    require_order_venue(
        tx,
        &world,
        resident.get(1),
        resident.get(2),
        resident.get(3),
        &requested,
    )
    .await?;
    let venue = requested.as_str();
    let row = tx
        .query_opt(
            "SELECT seller,leader,version FROM frontier_market_orders WHERE id=$1 AND world_id=$2 AND venue_id=$3",
            &[&order.to_string(), &world, &venue],
        )
        .await
        .map_err(busy)?
        .ok_or_else(missing)?;
    if let Some(expected) = version {
        if expected != row.get::<_, i32>(2) {
            return Err(conflict("VERSION_CONFLICT", "竞价已变化，请刷新订单"));
        }
        Ok(row.get(1))
    } else {
        Ok(Some(row.get(0)))
    }
}

pub(super) async fn apply(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    action: Action,
) -> Result<Value> {
    let key = action.key.to_string();
    match action.kind.as_str() {
        "market.list" => list(tx, actor, &key, parse(action.args)?).await,
        "market.buy" => buy(tx, actor, &key, parse(action.args)?).await,
        "market.bid" => auction::bid(tx, actor, &key, parse(action.args)?).await,
        "market.cancel" => cancel(tx, actor, parse(action.args)?).await,
        "market.claim" => claim(tx, actor, &key, parse(action.args)?).await,
        _ => Err(invalid("未知交易操作")),
    }
}

async fn list(tx: &Transaction<'_>, actor: &Actor<'_>, key: &str, input: List) -> Result<Value> {
    let venue = input.venue_id.as_str();
    let village = require_order_venue(tx, &actor.world, actor.x, actor.y, true, venue).await?;
    if !(1..=1_000_000_000).contains(&input.price)
        || !(1..=20).contains(&input.lots.len())
        || input
            .lots
            .iter()
            .any(|l| l.quantity <= 0 || l.batch_id.is_empty() || l.batch_id.len() > 128)
    {
        return Err(invalid("需要有效价格和 1 到 20 个非空批次"));
    }
    let ids: Vec<_> = input.lots.iter().map(|l| l.batch_id.as_str()).collect();
    if ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len() {
        return Err(invalid("不能重复填写同一批次"));
    }
    let fee: i32 = tx
        .query_one("SELECT market_fee_bp FROM economy FOR SHARE", &[])
        .await
        .map_err(busy)?
        .get(0);
    if fee != input.fee_bp {
        return Err(conflict("PRICE_CHANGED", "请重新读取市场手续费"));
    }
    let now: i64 = tx
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint",
            &[],
        )
        .await
        .map_err(busy)?
        .get(0);
    if !(now + 300_000..=now + 86_400_000).contains(&input.ends_at_ms) {
        return Err(invalid("订单期限须为 5 分钟到 24 小时"));
    }
    let slot = if village {
        if input.slot_id.is_some() {
            return Err(invalid("村庄摊位在挂单时分配，无需柜台编号"));
        }
        super::village_market::stall(tx, actor, venue).await?
    } else {
        input
            .slot_id
            .ok_or_else(|| invalid("请提供塔柜台编号"))?
            .to_string()
    };
    let ok: bool = tx.query_one(
        "SELECT EXISTS(SELECT FROM frontier_market_slots WHERE id=$1 AND owner=$2 AND world_id=$3
           AND venue_id=$4 AND expires_at>=to_timestamp($5::bigint::double precision/1000))",
        &[&slot,&actor.id,&actor.world,&venue,&input.ends_at_ms],
    ).await.map_err(busy)?.get(0);
    if !ok {
        return Err(conflict(
            "SLOT_UNAVAILABLE",
            "需要本场所本人摊位，且塔柜台租期必须覆盖订单截止",
        ));
    }
    tx.execute(
        "UPDATE frontier_market_orders SET status='expired',closed_at=ends_at,version=version+1
         WHERE slot_id=$1 AND status='active' AND leader IS NULL AND ends_at<=clock_timestamp()",
        &[&slot],
    )
    .await
    .map_err(busy)?;
    let batches = tx.query(
        "SELECT id,item,quantity,expires_at IS NULL OR expires_at>to_timestamp($3::bigint::double precision/1000)
         FROM inventory_batches WHERE owner=$1 AND id=ANY($2) FOR UPDATE",
        &[&actor.id,&ids,&input.ends_at_ms],
    ).await.map_err(busy)?;
    if batches.len() != input.lots.len() {
        return Err(conflict("BATCH_MISSING", "库存批次不存在"));
    }
    let item: &str = batches[0].get(1);
    let tradable = matches!(item, "wood" | "stone" | "iron_ore" | "herb" | "fish")
        || item
            .strip_prefix("crop:")
            .is_some_and(|i| i.parse::<u8>().is_ok_and(|n| n < 15 && n.to_string() == i));
    let tradable = tradable
        || tx
            .query_one(
                "SELECT EXISTS(SELECT FROM frontier_processing_recipes WHERE item=$1 UNION ALL SELECT FROM frontier_livestock_catalog WHERE item=$1)",
                &[&item],
            )
            .await
            .map_err(busy)?
            .get::<_, bool>(0);
    if !tradable || batches.iter().any(|b| b.get::<_, &str>(1) != item) {
        return Err(invalid("一笔订单只能托管同一种可交易物品"));
    }
    let order = Uuid::new_v4().to_string();
    let kind = match input.kind {
        Kind::Fixed => "fixed",
        Kind::Auction => "auction",
    };
    if tx.query_opt(
        "INSERT INTO frontier_market_orders(id,slot_id,world_id,venue_id,seller,item,price,fee_bp,listed_at,ends_at,kind)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,to_timestamp($9::bigint::double precision/1000),
             to_timestamp($10::bigint::double precision/1000),$11)
         ON CONFLICT(slot_id) WHERE status='active' DO NOTHING RETURNING id",
        &[&order,&slot,&actor.world,&venue,&actor.id,&item,&input.price,&fee,&now,&input.ends_at_ms,&kind],
    ).await.map_err(busy)?.is_none() { return Err(conflict("SLOT_OCCUPIED","柜台已有活跃订单")); }
    for lot in input.lots {
        let batch = batches
            .iter()
            .find(|b| b.get::<_, &str>(0) == lot.batch_id)
            .ok_or_else(|| conflict("BATCH_MISSING", "库存批次不存在"))?;
        let have: i32 = batch.get(2);
        if have < lot.quantity {
            return Err(conflict("INVALID_LOT", "数量超过库存"));
        }
        if !batch.get::<_, bool>(3) {
            return Err(conflict("EXPIRED", "货物保鲜期必须晚于订单截止"));
        }
        tx.execute(
            "INSERT INTO frontier_market_lots(order_id,batch_id,quantity,created_at,expires_at,source_key,cook_level)
             SELECT $1,id,$2,created_at,expires_at,source_key,cook_level FROM inventory_batches WHERE id=$3",
            &[&order,&lot.quantity,&lot.batch_id],
        ).await.map_err(busy)?;
        if have == lot.quantity {
            tx.execute(
                "DELETE FROM inventory_batches WHERE id=$1",
                &[&lot.batch_id],
            )
            .await
            .map_err(busy)?;
        } else {
            tx.execute(
                "UPDATE inventory_batches SET quantity=quantity-$2 WHERE id=$1",
                &[&lot.batch_id, &lot.quantity],
            )
            .await
            .map_err(busy)?;
        }
        material(tx, actor.id, key, &lot.batch_id, item, -lot.quantity).await?;
    }
    Ok(json!({"order_id":order,"kind":kind,"order_version":1,"ends_at_ms":input.ends_at_ms}))
}

async fn buy(tx: &Transaction<'_>, actor: &Actor<'_>, key: &str, input: Buy) -> Result<Value> {
    let venue = input.venue_id.as_str();
    if require_order_venue(tx, &actor.world, actor.x, actor.y, true, venue).await? {
        super::village_market::lock_village(tx, venue).await?;
    }
    let order = input.order_id.to_string();
    let row = tx
        .query_opt(
            "SELECT seller,price,fee_coins,status,version FROM frontier_market_orders
         WHERE id=$1 AND world_id=$2 AND venue_id=$3 AND kind='fixed' FOR UPDATE",
            &[&order, &actor.world, &venue],
        )
        .await
        .map_err(busy)?
        .ok_or_else(missing)?;
    let seller: &str = row.get(0);
    if actor.id == seller {
        return Err(invalid("不能购买自己的订单"));
    }
    let (price, fee) = (
        i64::from(row.get::<_, i32>(1)),
        i64::from(row.get::<_, i32>(2)),
    );
    if row.get::<_, &str>(3) != "active" {
        return Err(conflict("ORDER_CLOSED", "订单已关闭"));
    }
    if input.order_version != row.get::<_, i32>(4) || i64::from(input.max_coins) < price {
        return Err(conflict("PRICE_CHANGED", "请重新读取订单版本与价格"));
    }
    let closed=tx.query_opt(
        "UPDATE frontier_market_orders SET status='sold',buyer=$2,version=version+1,closed_at=clock_timestamp()
         WHERE id=$1 AND ends_at>clock_timestamp() RETURNING version", &[&order,&actor.id],
    ).await.map_err(busy)?.ok_or_else(||conflict("EXPIRED","订单已到期"))?;
    let balance = wallet(tx, actor.id, key, -price, 0, "柜台购买").await?;
    // Order IDs cannot collide with request UUIDs in the seller's ledger.
    wallet(
        tx,
        seller,
        &format!("market-sale:{order}"),
        price - fee,
        0,
        "柜台出售",
    )
    .await?;
    Ok(
        json!({"order_id":order,"order_version":closed.get::<_,i32>(0),"price":price,
        "fee_coins":fee,"seller_income":price-fee,"balance":balance,"claim_id":order}),
    )
}

async fn cancel(tx: &Transaction<'_>, actor: &Actor<'_>, input: Cancel) -> Result<Value> {
    let venue = input.venue_id.as_str();
    require_order_venue(tx, &actor.world, actor.x, actor.y, true, venue).await?;
    let id = input.order_id.to_string();
    let row=tx.query_opt(
        "UPDATE frontier_market_orders SET status='cancelled',closed_at=clock_timestamp(),version=version+1
         WHERE id=$1 AND world_id=$2 AND venue_id=$3 AND seller=$4 AND version=$5
            AND status='active' AND leader IS NULL AND ends_at>clock_timestamp() RETURNING version",
        &[&id,&actor.world,&venue,&actor.id,&input.order_version],
    ).await.map_err(busy)?.ok_or_else(missing)?;
    Ok(json!({"order_id":id,"order_version":row.get::<_,i32>(0),"claim_id":id}))
}

async fn claim(tx: &Transaction<'_>, actor: &Actor<'_>, key: &str, input: Claim) -> Result<Value> {
    let venue = input.venue_id.as_str();
    require_order_venue(tx, &actor.world, actor.x, actor.y, true, venue).await?;
    let order = input.order_id.to_string();
    if input.quantity <= 0 {
        return Err(invalid("领取数量须为正整数"));
    }
    let row = tx
        .query_opt(
            "SELECT item FROM frontier_market_orders WHERE id=$1 AND world_id=$2 AND venue_id=$3
         AND status<>'active' AND coalesce(buyer,seller)=$4",
            &[&order, &actor.world, &venue, &actor.id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(missing)?;
    let item: &str = row.get(0);
    let id = Uuid::new_v4().to_string();
    let lot = tx
        .query_opt(
            "UPDATE frontier_market_lots SET claimed=claimed+$3 WHERE order_id=$1 AND batch_id=$2
          AND quantity-claimed-spoiled>=$3 AND (expires_at IS NULL OR expires_at>clock_timestamp())
         RETURNING quantity-claimed-spoiled AS remaining",
            &[&order, &input.batch_id, &input.quantity],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("LOT_UNAVAILABLE", "可领取数量不足或货物已过期"))?;
    let inserted=tx.execute(
        "INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key,cook_level)
         SELECT $1,$2,$3,$4,created_at,expires_at,source_key,cook_level FROM frontier_market_lots
         WHERE order_id=$5 AND batch_id=$6 AND
           (SELECT count(*) FROM inventory_batches WHERE owner=$2 AND (expires_at IS NULL OR expires_at>statement_timestamp()))<frontier_inventory_limit($2)",
        &[&id,&actor.id,&item,&input.quantity,&order,&input.batch_id],
    ).await.map_err(busy)?;
    if inserted == 0 {
        return Err(conflict("NO_SPACE", "背包已满，货物仍在原交易塔"));
    }
    material(tx, actor.id, key, &id, item, input.quantity).await?;
    Ok(
        json!({"order_id":order,"batch_id":id,"quantity":input.quantity,"remaining":lot.get::<_,i32>(0)}),
    )
}

pub(super) async fn material(
    tx: &Transaction<'_>,
    owner: &str,
    key: &str,
    batch: &str,
    item: &str,
    quantity: i32,
) -> Result<()> {
    tx.execute(
        "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
        &[&owner, &key, &batch, &item, &quantity],
    )
    .await
    .map_err(busy)?;
    Ok(())
}

pub(super) async fn wallet(
    tx: &Transaction<'_>,
    owner: &str,
    key: &str,
    delta: i64,
    frozen_delta: i64,
    reason: &str,
) -> Result<i64> {
    if delta < 0 && frozen_delta <= 0 {
        super::budget::charge(tx, owner, -delta).await?;
    }
    let balance: i64 = tx
        .query_opt(
            "UPDATE players SET balance=balance+$2,revision=revision+CASE WHEN $3 THEN 1 ELSE 0 END
         WHERE id=$1 AND balance+$2>=0 RETURNING balance",
            &[&owner, &delta, &(delta >= 0)],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("INSUFFICIENT_FUNDS", "鲸币不足"))?
        .get(0);
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason,frozen_delta) VALUES($1,$2,$3,$4,$5,$6)",
        &[&owner, &key, &delta, &balance, &reason,&frozen_delta],
    )
    .await
    .map_err(busy)?;
    Ok(balance)
}

pub(super) fn schedule(game: Game) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(err) = settle(&game).await {
                eprintln!("frontier market: {}", err.1);
            }
        }
    });
}

async fn settle(game: &Game) -> Result<()> {
    let mut db = game.pool.get().await.map_err(busy)?;
    auction::settle_due(&mut db).await?;
    let tx = db.transaction().await.map_err(busy)?;
    tx.execute(
        "WITH due AS (SELECT id FROM frontier_market_orders WHERE status='active' AND leader IS NULL AND ends_at<=now()
            ORDER BY ends_at,id LIMIT 64 FOR UPDATE SKIP LOCKED)
         UPDATE frontier_market_orders o SET status='expired',closed_at=ends_at,version=version+1
         FROM due WHERE due.id=o.id",&[],
    ).await.map_err(busy)?;
    tx.execute(
        "WITH due AS (SELECT l.order_id,l.batch_id FROM frontier_market_lots l
            JOIN frontier_market_orders o ON o.id=l.order_id WHERE o.status<>'active'
            AND l.expires_at<=now() AND l.quantity>l.claimed+l.spoiled
            ORDER BY l.expires_at,l.order_id,l.batch_id LIMIT 128 FOR UPDATE OF l SKIP LOCKED)
         UPDATE frontier_market_lots l SET spoiled=quantity-claimed,spoiled_at=expires_at
         FROM due WHERE due.order_id=l.order_id AND due.batch_id=l.batch_id",
        &[],
    )
    .await
    .map_err(busy)?;
    tx.commit().await.map_err(busy)?;
    Ok(())
}
