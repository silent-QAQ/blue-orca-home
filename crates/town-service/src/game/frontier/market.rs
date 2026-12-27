use super::{
    Action, ApiError, Game, Reply, Result, busy, conflict, invalid, orders, work::Actor,
    world::tower,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

const SLOT_LIMIT: i64 = 3;
const RENT_HOURS: i32 = 24;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sale {
    batch_id: String,
    quantity: i32,
    market_day: String,
}

pub(super) async fn describe(
    tx: &Transaction<'_>,
    who: &str,
    data: &mut Value,
    outdoors: bool,
) -> Result<()> {
    if !outdoors {
        return Ok(());
    }
    let row = tx
        .query_one("SELECT world_id,x,y FROM players WHERE id=$1", &[&who])
        .await
        .map_err(busy)?;
    let village = super::village_market::nearby(tx, row.get(0), row.get(1), row.get(2)).await?;
    let at_tower = data["location"]["tower_id"].is_string();
    data["location"]["market_venue_id"] = if at_tower {
        data["location"]["tower_id"].clone()
    } else {
        json!(village)
    };
    if data["work"].is_null()
        && let Some(actions) = data["allowed_actions"].as_array_mut()
    {
        if at_tower {
            actions.extend(["market.sell", "market.rent", "market.renew"].map(Value::from));
        }
        if at_tower || village.is_some() {
            actions.extend(
                ["market.buy", "market.bid", "market.cancel", "market.claim"].map(Value::from),
            );
            if at_tower || tx.query_one("SELECT EXISTS(SELECT FROM frontier_village_members WHERE resident=$1 AND village=$2)", &[&who,&village]).await.map_err(busy)?.get::<_,bool>(0) {
                actions.push(Value::from("market.list"));
            }
        }
    }
    Ok(())
}

pub(super) async fn require_order_venue(
    tx: &Transaction<'_>,
    world: &str,
    x: i32,
    y: i32,
    outdoors: bool,
    requested: &str,
) -> Result<bool> {
    if require_venue(x, y, outdoors, requested).is_ok() {
        return Ok(false);
    }
    if outdoors
        && super::village_market::nearby(tx, world, x, y)
            .await?
            .as_deref()
            == Some(requested)
    {
        return Ok(true);
    }
    Err(ApiError(
        StatusCode::FORBIDDEN,
        "NOT_AT_VENUE",
        "请到指定传送塔或开放的村庄集市范围内办理".into(),
    ))
}

pub(super) fn require_venue(
    x: i32,
    y: i32,
    outdoors: bool,
    requested: &str,
) -> Result<&'static str> {
    tower(x, y)
        .filter(|id| outdoors && *id == requested)
        .ok_or_else(|| {
            ApiError(
                StatusCode::FORBIDDEN,
                "NOT_AT_VENUE",
                "请到指定传送塔范围内办理".into(),
            )
        })
}

pub(super) async fn venue(
    State(g): State<Game>,
    h: HeaderMap,
    Path(venue_id): Path<String>,
    Query(page): Query<orders::Page>,
) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    // Hold the location stable until the venue read completes.
    let row = tx
        .query_opt(
            "SELECT world_id,x,y,inside IS NULL,revision,suspended FROM players WHERE id=$1 FOR SHARE",
            &[&p.id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if row.get::<_, bool>(5) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "NO_PERMISSION",
            "居民已暂停操作".into(),
        ));
    }
    let world: String = row.get(0);
    let village =
        require_order_venue(&tx, &world, row.get(1), row.get(2), row.get(3), &venue_id).await?;
    let venue = venue_id.as_str();
    let mut result: Value = tx
        .query_one(
            "WITH t AS (SELECT clock_timestamp() AS stamp)
             SELECT jsonb_build_object(
                'server_time',to_char(t.stamp AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'),
                'rent_coins',e.tower_rent_coins,
                'active_slots',count(s.id),
                'slots',coalesce(jsonb_agg(jsonb_build_object('slot_id',s.id,
                    'expires_at',to_char(s.expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))
                    ORDER BY s.expires_at,s.id) FILTER(WHERE s.world_id=$2 AND s.venue_id=$3),'[]'::jsonb))
             FROM t CROSS JOIN economy e
             LEFT JOIN frontier_market_slots s ON s.owner=$1 AND s.expires_at>t.stamp AND s.village IS NULL
             GROUP BY t.stamp,e.tower_rent_coins",
            &[&p.id, &world, &venue],
        )
        .await
        .map_err(busy)?
        .get(0);
    result["world_id"] = json!(world);
    result["venue_id"] = json!(venue);
    result["revision"] = json!(row.get::<_, i64>(4));
    result["slot_limit"] = json!(SLOT_LIMIT);
    result["rent_hours"] = json!(RENT_HOURS);
    if village {
        result["kind"] = json!("village");
        result["rent_coins"] = Value::Null;
        result["rent_hours"] = Value::Null;
        result["slot_limit"] = json!(1);
        result["tower_active_slots"] = result["active_slots"].clone();
        result["active_slots"] = json!(0);
        let state = super::village::bill(&tx, venue).await?;
        result["paused"] = state["paused"].clone();
        result["member"] = json!(tx.query_one("SELECT EXISTS(SELECT FROM frontier_village_members WHERE resident=$1 AND village=$2)", &[&p.id,&venue]).await.map_err(busy)?.get::<_,bool>(0));
        result["stall_capacity"] = json!(super::village_market::capacity(&tx, venue).await?);
    }
    orders::browse(&tx, &p.id, &world, venue, page, &mut result).await?;
    tx.commit().await.map_err(busy)?;
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rent {
    venue_id: String,
    rent_coins: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Renew {
    venue_id: String,
    rent_coins: i32,
    slot_id: Uuid,
}

// Caller holds the player's row lock through version check and receipt commit.
pub(super) async fn rent(tx: &Transaction<'_>, actor: &Actor<'_>, action: Action) -> Result<Value> {
    let (venue_id, quoted, renewal) = if action.kind == "market.renew" {
        let r: Renew = serde_json::from_value(action.args).map_err(|_| invalid("续租参数无效"))?;
        (r.venue_id, r.rent_coins, Some(r.slot_id.to_string()))
    } else {
        let r: Rent = serde_json::from_value(action.args).map_err(|_| invalid("租槽参数无效"))?;
        (r.venue_id, r.rent_coins, None)
    };
    let venue = require_venue(actor.x, actor.y, true, &venue_id)?;
    let coins: i32 = tx
        .query_one("SELECT tower_rent_coins FROM economy FOR SHARE", &[])
        .await
        .map_err(busy)?
        .get(0);
    if coins != quoted {
        return Err(conflict("PRICE_CHANGED", "柜台租金已变，请重新查询"));
    }
    // Sample one database time after acquiring locks; expiry and the limit use the same boundary.
    let stamp: String = tx
        .query_one(
            "SELECT date_trunc('milliseconds',clock_timestamp())::text",
            &[],
        )
        .await
        .map_err(busy)?
        .get(0);
    let (slot_id, expires_at): (String, String) = if let Some(id) = renewal {
        let row = tx
            .query_opt(
                "UPDATE frontier_market_slots SET expires_at=expires_at+make_interval(hours=>$6)
                 WHERE id=$1 AND owner=$2 AND world_id=$3 AND venue_id=$4 AND expires_at>$5::text::timestamptz
                 RETURNING to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
                &[&id, &actor.id, &actor.world, &venue, &stamp, &RENT_HOURS],
            )
            .await
            .map_err(busy)?
            .ok_or_else(|| conflict("SLOT_UNAVAILABLE", "该柜台不在本场所、非本人所有或租约已到期"))?;
        (id, row.get(0))
    } else {
        let id = Uuid::new_v4().to_string();
        let row = tx
            .query_opt(
                "INSERT INTO frontier_market_slots (id,owner,world_id,venue_id,started_at,expires_at)
                 SELECT $1,$2,$3,$4,$5::text::timestamptz,$5::text::timestamptz+make_interval(hours=>$6)
                 WHERE (SELECT count(*) FROM frontier_market_slots WHERE owner=$2 AND village IS NULL AND expires_at>$5::text::timestamptz)<$7
                 RETURNING to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
                &[&id, &actor.id, &actor.world, &venue, &stamp, &RENT_HOURS, &SLOT_LIMIT],
            )
            .await
            .map_err(busy)?
            .ok_or_else(|| conflict("CAP_REACHED", "同一居民最多租用 3 个活跃柜台"))?;
        (id, row.get(0))
    };
    let charge = i64::from(coins);
    super::budget::charge(tx, actor.id, charge).await?;
    let balance: i64 = tx
        .query_opt(
            "UPDATE players SET balance=balance-$2 WHERE id=$1 AND balance>=$2 RETURNING balance",
            &[&actor.id, &charge],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("INSUFFICIENT_FUNDS", "鲸币不足，无法支付柜台租金"))?
        .get(0);
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'传送塔柜台租金')",
        &[&actor.id, &action.key.to_string(), &(-charge), &balance],
    )
    .await
    .map_err(busy)?;
    Ok(
        json!({"slot_id":slot_id,"world_id":actor.world,"venue_id":venue,
        "expires_at":expires_at,"rent_coins":coins,"balance":balance}),
    )
}

struct Quote {
    world: String,
    tower: &'static str,
    revision: i64,
    day: String,
    stamp: String,
    earned: i64,
    cap: i64,
}

async fn quote(tx: &Transaction<'_>, id: &str) -> Result<Quote> {
    let row = tx
        .query_opt(
            "SELECT world_id,x,y,revision,suspended
         FROM players WHERE id=$1 AND inside IS NULL FOR SHARE",
            &[&id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if row.get(4) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "NO_PERMISSION",
            "居民已暂停操作".into(),
        ));
    }
    let tower = tower(row.get(1), row.get(2)).ok_or_else(|| {
        ApiError(
            StatusCode::FORBIDDEN,
            "NOT_AT_TOWER",
            "请到传送塔内办理官收".into(),
        )
    })?;
    let world: String = row.get(0);
    let time = tx
        .query_one(
            r#"WITH t AS (SELECT frontier_market_now() AS stamp)
           SELECT to_char(stamp AT TIME ZONE 'Asia/Shanghai','YYYY-MM-DD'),
                  to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') FROM t"#,
            &[],
        )
        .await
        .map_err(busy)?;
    let day: String = time.get(0);
    ensure_day(tx, &world, &day).await?;
    let limit = tx
        .query_one(
            "SELECT d.daily_cap::bigint,coalesce(sum(s.income),0)::bigint
         FROM frontier_market_days d LEFT JOIN frontier_official_sales s
           ON s.world_id=d.world_id AND s.day=d.day AND s.owner=$3
         WHERE d.world_id=$1 AND d.day=$2::text::date GROUP BY d.daily_cap",
            &[&world, &day, &id],
        )
        .await
        .map_err(busy)?;
    Ok(Quote {
        world,
        tower,
        revision: row.get(3),
        day,
        stamp: time.get(1),
        cap: limit.get(0),
        earned: limit.get(1),
    })
}

async fn ensure_day(tx: &Transaction<'_>, world: &str, day: &str) -> Result<()> {
    tx.execute(
        r#"WITH new_day AS (
             INSERT INTO frontier_market_days(world_id,day,daily_cap)
             SELECT $1,$2::text::date,daily_cap FROM economy
             ON CONFLICT DO NOTHING RETURNING world_id,day
           ), crop_prices AS (
             SELECT 'crop:'||p.id AS item,p.price,p.crop_version,
                    row_number() OVER(ORDER BY md5($1||$2||p.id::text),p.id) AS rank
             FROM prices p
           ), all_prices AS (
             SELECT item,price,1 AS group_size,rank<=3 AS doubled,crop_version AS source_version
             FROM crop_prices
             UNION ALL SELECT 'wood',1,4,false,NULL::bigint
             UNION ALL SELECT 'stone',1,4,false,NULL::bigint
             UNION ALL SELECT 'iron_ore',1,1,false,NULL::bigint
             UNION ALL SELECT 'herb',1,1,false,NULL::bigint
             UNION ALL SELECT 'fish',2,1,false,NULL::bigint
             UNION ALL SELECT item,price,1,false,NULL::bigint FROM frontier_processing_recipes
             UNION ALL SELECT item,price,1,false,NULL::bigint FROM frontier_livestock_catalog
           )
           INSERT INTO frontier_market_prices(world_id,day,item,price,group_size,doubled,source_version)
           SELECT world_id,day,item,price*CASE WHEN doubled THEN 2 ELSE 1 END,group_size,doubled,source_version
           FROM new_day CROSS JOIN all_prices"#,
        &[&world,&day],
    ).await.map_err(busy)?;
    Ok(())
}

pub(super) async fn current(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    let Quote {
        world,
        tower,
        day,
        stamp,
        revision,
        cap,
        earned,
    } = quote(&tx, &p.id).await?;
    let rows = tx
        .query(
            "SELECT item,price,group_size,doubled FROM frontier_market_prices
         WHERE world_id=$1 AND day=$2::text::date ORDER BY item",
            &[&world, &day],
        )
        .await
        .map_err(busy)?;
    let prices: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({"item":r.get::<_,String>(0),
        "price":r.get::<_,i32>(1),"group_size":r.get::<_,i32>(2),"doubled":r.get::<_,bool>(3)})
        })
        .collect();
    let remaining = (cap - earned).max(0);
    // Each preview is an independent alternative, never a reservation.
    let previews: Value = tx
        .query_one(
            "WITH options AS (
           SELECT b.id AS batch_id,b.item,b.quantity,p.price,p.group_size,
                  least(b.quantity/p.group_size,$4::bigint/p.price) AS groups,b.expires_at
           FROM inventory_batches b JOIN frontier_market_prices p ON p.item=b.item
           WHERE b.owner=$1 AND p.world_id=$2 AND p.day=$3::text::date
             AND (b.expires_at IS NULL OR b.expires_at>$5::text::timestamptz))
         SELECT coalesce(jsonb_agg(jsonb_build_object('batch_id',batch_id,'item',item,
             'groups',groups,'quantity',groups*group_size,'leftover',quantity-groups*group_size,
             'income',groups*price) ORDER BY expires_at,batch_id),'[]'::jsonb) FROM options",
            &[&p.id, &world, &day, &remaining, &stamp],
        )
        .await
        .map_err(busy)?
        .get(0);
    tx.commit().await.map_err(busy)?;
    Ok(Json(
        json!({"server_time":stamp,"market_day":day,"world_id":world,
        "tower_id":tower,"revision":revision,"daily_cap":cap,"earned":earned,
        "remaining":remaining,"prices":prices,"previews":previews}),
    ))
}

pub(super) async fn sell(tx: &Transaction<'_>, id: &str, action: Action) -> Result<Value> {
    let sale: Sale = serde_json::from_value(action.args).map_err(|_| invalid("收购参数无效"))?;
    if sale.quantity <= 0 {
        return Err(invalid("出售数量必须为正整数"));
    }
    let Quote {
        world,
        day,
        cap,
        earned,
        ..
    } = quote(tx, id).await?;
    if sale.market_day != day {
        return Err(conflict("MARKET_CHANGED", "市场日已切换，请重新查看行情"));
    }
    let batch = tx
        .query_opt(
            "SELECT item,quantity
         FROM inventory_batches WHERE id=$1 AND owner=$2 FOR UPDATE",
            &[&sale.batch_id, &id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("BATCH_MISSING", "库存批次不存在"))?;
    let item: String = batch.get(0);
    let have: i32 = batch.get(1);
    // Recheck after all potentially blocking locks. Bind the sale journal to
    // the same instant as the expiry and Shanghai day checks.
    let checked = tx
        .query_one(
            "WITH t AS (SELECT frontier_market_now() AS stamp)
         SELECT stamp::text, (stamp AT TIME ZONE 'Asia/Shanghai')::date=$2::text::date,
           expires_at IS NOT NULL AND expires_at<=stamp
         FROM t,inventory_batches WHERE id=$1",
            &[&sale.batch_id, &day],
        )
        .await
        .map_err(busy)?;
    if !checked.get::<_, bool>(1) {
        return Err(conflict("MARKET_CHANGED", "市场日已切换，请重新查看行情"));
    }
    if checked.get(2) {
        return Err(conflict("BATCH_EXPIRED", "过期物品不能出售"));
    }
    let price=tx.query_opt(
        "SELECT price,group_size FROM frontier_market_prices WHERE world_id=$1 AND day=$2::text::date AND item=$3",
        &[&world,&day,&item],
    ).await.map_err(busy)?.ok_or_else(||conflict("ITEM_NOT_BUYABLE","该物品没有官方收购价"))?;
    let (unit, group) = (price.get::<_, i32>(0), price.get::<_, i32>(1));
    if sale.quantity > have || sale.quantity % group != 0 {
        return Err(conflict(
            "INVALID_LOT",
            &format!("数量须为整组且不超过库存（每组 {group}，库存 {have}）"),
        ));
    }
    let amount = i64::from(sale.quantity / group) * i64::from(unit);
    if earned + amount > cap {
        return Err(conflict(
            "DAILY_CAP",
            &format!(
                "超过每日 {cap} 鲸币额度，本批最多可售 {} 份",
                ((cap - earned).max(0) / i64::from(unit)).min(i64::from(have / group))
                    * i64::from(group)
            ),
        ));
    }
    let changed = if sale.quantity == have {
        tx.execute(
            "DELETE FROM inventory_batches WHERE id=$1",
            &[&sale.batch_id],
        )
        .await
    } else {
        tx.execute(
            "UPDATE inventory_batches SET quantity=quantity-$2 WHERE id=$1",
            &[&sale.batch_id, &sale.quantity],
        )
        .await
    }
    .map_err(busy)?;
    if changed != 1 {
        return Err(conflict("BATCH_CHANGED", "库存已改变，请重新读取"));
    }
    tx.execute(
        "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
        &[
            &id,
            &action.key.to_string(),
            &sale.batch_id,
            &item,
            &(-sale.quantity),
        ],
    )
    .await
    .map_err(busy)?;
    let balance: i64 = tx
        .query_one(
            "UPDATE players SET balance=balance+$2 WHERE id=$1 RETURNING balance",
            &[&id, &amount],
        )
        .await
        .map_err(busy)?
        .get(0);
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'官方收购')",
        &[&id, &action.key.to_string(), &amount, &balance],
    )
    .await
    .map_err(busy)?;
    tx.execute("INSERT INTO frontier_official_sales(owner,world_id,day,request_key,item,quantity,income,at) VALUES($1,$2,$3::text::date,$4,$5,$6,$7,$8::text::timestamptz)",
        &[&id,&world,&day,&action.key.to_string(),&item,&sale.quantity,&amount,&checked.get::<_,&str>(0)]).await.map_err(busy)?;
    Ok(
        json!({"item":item,"quantity":sale.quantity,"groups":sale.quantity/group,
        "unit_price":unit,"income":amount,"earned_today":earned+amount,
        "remaining_today":cap-earned-amount,"balance":balance,"batch_id":sale.batch_id}),
    )
}
