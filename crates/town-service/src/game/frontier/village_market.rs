use super::{
    Action, CENTER, Result, busy, conflict, home, invalid, village,
    work::{Actor, coord},
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::Value;

pub(super) async fn nearby(
    tx: &Transaction<'_>,
    world: &str,
    x: i32,
    y: i32,
) -> Result<Option<String>> {
    Ok(tx
        .query_opt(
            "SELECT village FROM frontier_village_markets WHERE world_id=$1
        AND $2 BETWEEN x AND x+7 AND $3 BETWEEN y AND y+5 AND opened_at<=clock_timestamp()",
            &[&world, &x, &y],
        )
        .await
        .map_err(busy)?
        .map(|r| r.get(0)))
}

pub(super) async fn details(tx: &Transaction<'_>, village: &str) -> Result<Value> {
    Ok(tx.query_one("SELECT jsonb_build_object('building',(SELECT jsonb_build_object(
        'venue_id',village,'x',x-$2,'y',y-$2,'width',8,'height',6,'level',level,
        'ready_at',ready_at,'open',opened_at<=clock_timestamp()) FROM frontier_village_markets WHERE village=$1),
        'materials',coalesce((SELECT jsonb_object_agg(item,quantity) FROM frontier_village_market_materials WHERE village=$1),'{}'::jsonb))",
        &[&village,&CENTER]).await.map_err(busy)?.get(0))
}

pub(super) async fn build(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let row = tx
        .query_opt(
            "SELECT v.id,v.x-v.half,v.y-v.half,v.x+v.half-1,v.y+v.half-1,v.mayor
        FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
        WHERE m.resident=$1 AND v.world_id=$2 FOR UPDATE OF v",
            &[&p.id, &p.world],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NO_VILLAGE", "请先加入本世界的村庄"))?;
    let id: &str = row.get(0);
    let key = a.key.to_string();
    if a.kind == "village.market.donate" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Donation {
            item: String,
            quantity: i32,
        }
        let d: Donation =
            serde_json::from_value(a.args).map_err(|_| invalid("请指定木材或石材及数量"))?;
        if !(1..=10000).contains(&d.quantity) || !matches!(d.item.as_str(), "wood" | "stone") {
            return Err(invalid("只接受 1 至 10000 份木材或石材"));
        }
        home::spend(tx, p.id, &key, &d.item, d.quantity).await?;
        tx.execute("INSERT INTO frontier_village_market_materials VALUES($1,$2,$3) ON CONFLICT(village,item)
            DO UPDATE SET quantity=frontier_village_market_materials.quantity+excluded.quantity",
            &[&id,&d.item,&d.quantity]).await.map_err(busy)?;
        log(tx, id, p.id, &key, &d.item, d.quantity).await?;
    } else {
        if row.get::<_, &str>(5) != p.id {
            return Err(conflict("NO_PERMISSION", "只有村长能建造或升级集市"));
        }
        if village::bill(tx, id).await?["paused"] == true {
            return Err(conflict("VILLAGE_IN_ARREARS", "请先补缴村庄维护费"));
        }
        let existing = tx.query_opt("SELECT level,x,y,ready_at<=clock_timestamp() FROM frontier_village_markets WHERE village=$1",&[&id]).await.map_err(busy)?;
        let (level, x, y) = if a.kind == "village.market.build" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Site {
                x: i32,
                y: i32,
            }
            let s: Site =
                serde_json::from_value(a.args).map_err(|_| invalid("请指定集市左上角"))?;
            let (x, y) = (coord(s.x)?, coord(s.y)?);
            if existing.is_some() {
                return Err(conflict("ALREADY_BUILT", "本村已有集市"));
            }
            (1, x, y)
        } else {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Empty {}
            let _: Empty =
                serde_json::from_value(a.args).map_err(|_| invalid("升级参数须为空对象"))?;
            let e = existing.ok_or_else(|| conflict("NO_MARKET", "请先建造集市"))?;
            let level = e.get::<_, i32>(0);
            if level >= 3 || !e.get::<_, bool>(3) {
                return Err(conflict("UPGRADE_UNAVAILABLE", "正在施工或已达到最高等级"));
            }
            (level + 1, e.get(1), e.get(2))
        };
        if (p.x - p.x.clamp(x, x + 7)).abs() + (p.y - p.y.clamp(y, y + 5)).abs() > 1 {
            return Err(conflict("NOT_AT_SITE", "请到集市场地附近"));
        }
        if level == 1 {
            if x < row.get::<_, i32>(1)
                || y < row.get::<_, i32>(2)
                || x + 7 > row.get::<_, i32>(3)
                || y + 5 > row.get::<_, i32>(4)
            {
                return Err(conflict("VILLAGE_BOUNDARY", "集市必须完整位于村内"));
            }
            super::village_facilities::validate_site(tx, p, (x, y), (x + 7, y + 5)).await?;
        }
        spend_materials(tx, id, p.id, &key, level).await?;
        let hours = 2 * level;
        tx.execute("INSERT INTO frontier_village_markets(village,world_id,x,y,level,ready_at,opened_at)
            SELECT $1,$2,$3,$4,$5,t.finish,t.finish FROM (SELECT clock_timestamp()+make_interval(hours=>$6) AS finish) t
            ON CONFLICT(village)
            DO UPDATE SET level=excluded.level,ready_at=excluded.ready_at", &[&id,&p.world,&x,&y,&level,&hours]).await.map_err(busy)?;
    }
    details(tx, id).await
}

pub(super) async fn spend_materials(
    tx: &Transaction<'_>,
    id: &str,
    resident: &str,
    key: &str,
    level: i32,
) -> Result<()> {
    for (item, amount) in [("wood", 20 * level), ("stone", 10 * level)] {
        if tx
            .execute(
                "UPDATE frontier_village_market_materials SET quantity=quantity-$3
                WHERE village=$1 AND item=$2 AND quantity>=$3",
                &[&id, &item, &amount],
            )
            .await
            .map_err(busy)?
            != 1
        {
            return Err(conflict(
                "INSUFFICIENT_MATERIALS",
                "公共工程专项库存的木材或石材不足",
            ));
        }
        log(tx, id, resident, key, item, -amount).await?;
    }
    Ok(())
}

async fn log(
    tx: &Transaction<'_>,
    id: &str,
    who: &str,
    key: &str,
    item: &str,
    delta: i32,
) -> Result<()> {
    tx.execute("INSERT INTO frontier_village_market_material_log(village,resident,operation,item,delta) VALUES($1,$2,$3,$4,$5)",
        &[&id,&who,&key,&item,&delta]).await.map_err(busy)?;
    Ok(())
}

pub(super) async fn capacity(tx: &Transaction<'_>, venue: &str) -> Result<i64> {
    Ok(tx
        .query_one(
            "SELECT (4::bigint << (level-CASE WHEN ready_at>clock_timestamp() THEN 1 ELSE 0 END))
        FROM frontier_village_markets WHERE village=$1",
            &[&venue],
        )
        .await
        .map_err(busy)?
        .get(0))
}

pub(super) async fn stall(tx: &Transaction<'_>, actor: &Actor<'_>, venue: &str) -> Result<String> {
    // Village billing holds the village row until commit, serializing capacity
    // and maintenance checks with donations and all competing new listings.
    if village::bill(tx, venue).await?["paused"] == true {
        return Err(conflict(
            "VILLAGE_IN_ARREARS",
            "集市欠费暂停新挂单，已有订单仍可处理",
        ));
    }
    if tx.query_opt("SELECT resident FROM frontier_village_members WHERE resident=$1 AND village=$2 FOR SHARE",
        &[&actor.id,&venue]).await.map_err(busy)?.is_none() {
        return Err(conflict("VILLAGE_MEMBERS_ONLY","只有本村村民可以挂单"));
    }
    let active: i64 = tx
        .query_one(
            "SELECT count(*) FROM frontier_market_orders o
         WHERE o.world_id=$1 AND o.venue_id=$2 AND o.status='active' AND o.seller<>$3
         AND (o.ends_at>clock_timestamp() OR o.leader IS NOT NULL)",
            &[&actor.world, &venue, &actor.id],
        )
        .await
        .map_err(busy)?
        .get(0);
    if active >= capacity(tx, venue).await? {
        return Err(conflict("MARKET_FULL", "本村集市摊位已满"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    Ok(tx.query_one("INSERT INTO frontier_market_slots(id,owner,world_id,venue_id,village,started_at,expires_at)
        VALUES($1,$2,$3,$4,$4,clock_timestamp(),'infinity')
        ON CONFLICT(village,owner) WHERE village IS NOT NULL DO UPDATE SET owner=excluded.owner RETURNING id",
        &[&id,&actor.id,&actor.world,&venue]).await.map_err(busy)?.get(0))
}

pub(super) async fn lock_village(tx: &Transaction<'_>, venue: &str) -> Result<()> {
    tx.query_one(
        "SELECT id FROM frontier_villages WHERE id=$1 FOR UPDATE",
        &[&venue],
    )
    .await
    .map_err(busy)?;
    Ok(())
}
