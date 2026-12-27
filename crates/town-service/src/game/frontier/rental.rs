use super::{Action, CENTER, Game, Reply, Result, busy, conflict, invalid, lock_profile};
use axum::{Json, extract::State, http::HeaderMap};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

const DAY: i64 = 86_400_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    daily: i32,
    max_days: i32,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sign {
    owner: String,
    version: i64,
    days: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Contract {
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bind {
    bound: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Renewal {
    id: Uuid,
    version: i64,
    days: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    id: Uuid,
    request_id: Uuid,
}

fn args<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| invalid("租住参数无效"))
}

pub(super) async fn counterparty(
    tx: &Transaction<'_>,
    actor: &str,
    a: &Action,
) -> Result<Option<String>> {
    match a.kind.as_str() {
        "rental.sign" => {
            let s: Sign = args(a.args.clone())?;
            Ok(Some(s.owner))
        }
        "rental.end" | "rental.renew" | "rental.confirm" => {
            let id = match a.kind.as_str() {
                "rental.renew" => args::<Renewal>(a.args.clone())?.id,
                "rental.confirm" => args::<Confirmation>(a.args.clone())?.id,
                _ => args::<Contract>(a.args.clone())?.id,
            };
            let row = tx
                .query_opt(
                    "SELECT CASE WHEN owner=$1 THEN tenant ELSE owner END FROM home_rentals
                 WHERE id=$2 AND (owner=$1 OR tenant=$1)",
                    &[&actor, &id.to_string()],
                )
                .await
                .map_err(busy)?;
            Ok(row.map(|r| r.get(0)))
        }
        _ => Ok(None),
    }
}

pub(super) async fn read(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock_profile(&tx, &p.id).await?;
    let r = tx.query_opt(
        "WITH tick AS MATERIALIZED (SELECT rental_ms() AS ms)
         SELECT jsonb_build_object(
           'own_offer',(SELECT to_jsonb(o) FROM home_rental_offers o WHERE owner=p.id),
           'door_offer',(SELECT to_jsonb(o)||jsonb_build_object('door_x',f.door_x-$2,'door_y',f.door_y-$2,
                'capacity',rental_capacity(f.level),'occupied',(SELECT count(*) FROM home_rentals r
                    WHERE r.owner=f.owner AND rental_active(r,tick.ms)))
                FROM home_rental_offers o JOIN frontier_homes f USING(owner)
                JOIN players host ON host.id=f.owner
                WHERE o.enabled AND NOT host.suspended AND f.owner<>p.id AND f.world_id=p.world_id
                  AND f.door_x=p.x AND f.door_y=p.y AND p.inside IS NULL),
           'renewal_requests',coalesce((SELECT jsonb_agg(to_jsonb(q) ORDER BY q.rental)
                FROM home_rental_requests q JOIN home_rentals r ON r.id=q.rental
                WHERE (r.owner=p.id OR r.tenant=p.id) AND r.end_ms>tick.ms),'[]'::jsonb),
           'renewal_offer',(SELECT to_jsonb(o) FROM home_rentals r JOIN home_rental_offers o USING(owner)
                WHERE r.tenant=p.id AND r.predecessor IS NULL AND r.closed_ms IS NULL
                AND r.end_ms>tick.ms AND o.enabled),
           'contracts',coalesce((SELECT jsonb_agg(to_jsonb(r) ORDER BY r.start_ms DESC,r.id)
                FROM (SELECT * FROM home_rentals WHERE owner=p.id OR tenant=p.id
                      ORDER BY (closed_ms IS NULL) DESC,start_ms DESC,id LIMIT 32) r),'[]'::jsonb))
         FROM players p CROSS JOIN tick WHERE p.id=$1", &[&p.id,&CENTER],
    ).await.map_err(busy)?.ok_or_else(|| conflict("NOT_JOINED","请先进入世界"))?;
    Ok(Json(r.get(0)))
}

async fn entry(tx: &Transaction<'_>, who: &str, key: &str, delta: i64, reason: &str) -> Result<()> {
    if delta == 0 {
        return Ok(());
    }
    if delta < 0 {
        super::budget::charge(tx, who, -delta).await?;
    }
    let r = tx
        .query_opt(
            "UPDATE players SET balance=balance+$2,revision=revision+1
         WHERE id=$1 AND balance+$2>=0 RETURNING balance",
            &[&who, &delta],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("INSUFFICIENT_FUNDS", "鲸币不足"))?;
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,$5)",
        &[&who, &key, &delta, &r.get::<_, i64>(0), &reason],
    )
    .await
    .map_err(busy)?;
    Ok(())
}

async fn sign(tx: &Transaction<'_>, who: &str, key: &str, s: Sign, now: i64) -> Result<Value> {
    if s.owner == who || !(1..=30).contains(&s.days) {
        return Err(invalid("不能租自己的住宅，租期须为 1 至 30 天"));
    }
    let r = tx
        .query_opt(
            "SELECT o.daily,o.max_days,o.version,rental_capacity(f.level),
            (SELECT count(*) FROM home_rentals r WHERE r.owner=f.owner AND rental_active(r,$3))
         FROM home_rental_offers o JOIN frontier_homes f USING(owner)
         JOIN players host ON host.id=f.owner JOIN players p ON p.id=$1
         WHERE o.owner=$2 AND o.enabled AND NOT host.suspended AND p.inside IS NULL
           AND f.world_id=p.world_id AND f.door_x=p.x AND f.door_y=p.y",
            &[&who, &s.owner, &now],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NO_OFFER", "请到有效出租住宅的门口"))?;
    if s.version != r.get::<_, i64>(2) || s.days > r.get::<_, i32>(1) {
        return Err(conflict("OFFER_CHANGED", "请重新读取房源报价"));
    }
    if r.get::<_, i64>(4) >= i64::from(r.get::<_, i32>(3)) {
        return Err(conflict("RENTAL_FULL", "住宅租住名额已满"));
    }
    if tx
        .query_one(
            "SELECT EXISTS(SELECT FROM home_rentals WHERE tenant=$1 AND closed_ms IS NULL)",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get(0)
    {
        return Err(conflict("RENTAL_EXISTS", "已有租约或等待上一份租约结算"));
    }
    let id = Uuid::new_v4().to_string();
    let total = i64::from(r.get::<_, i32>(0)) * i64::from(s.days);
    let end = now + DAY * i64::from(s.days);
    entry(tx, who, key, -total, "房租托管").await?;
    tx.execute(
        "INSERT INTO home_rentals(id,owner,tenant,start_ms,end_ms,total,due_ms,bound)
                VALUES($1,$2,$3,$4,$5,$6,$7,true)",
        &[&id, &s.owner, &who, &now, &end, &total, &(now + DAY)],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"id":id,"total":total,"end_ms":end,"bound":true}))
}

// Caller holds both residents' rows, in ID order, before touching the contract.
async fn settle(tx: &Transaction<'_>, id: &str, now: i64, end_early: bool) -> Result<Value> {
    let Some(r) = tx
        .query_opt(
            "SELECT owner,tenant,start_ms,end_ms,total,released,bound FROM home_rentals
         WHERE id=$1 AND closed_ms IS NULL FOR UPDATE",
            &[&id],
        )
        .await
        .map_err(busy)?
    else {
        return Ok(json!({"id":id,"closed":true}));
    };
    let (owner, tenant, start, end, total, released): (&str, &str, i64, i64, i64, i64) =
        (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
    let closed = end_early || now >= end;
    let elapsed = now.clamp(start, end) - start;
    let payable_ms = if closed { elapsed } else { elapsed / DAY * DAY };
    let earned = (total * payable_ms / (end - start)).max(released);
    let refund = if closed { total - earned } else { 0 };
    entry(
        tx,
        owner,
        &format!("rental:{id}:release:{earned}"),
        earned - released,
        "房租放款",
    )
    .await?;
    entry(
        tx,
        tenant,
        &format!("rental:{id}:refund"),
        refund,
        "房租退还",
    )
    .await?;
    let closed_at = closed.then_some(start + elapsed);
    tx.execute(
        "UPDATE home_rentals SET released=$2,closed_ms=$3,
        due_ms=$4,bound=bound AND $3::bigint IS NULL WHERE id=$1",
        &[
            &id,
            &earned,
            &closed_at,
            &(start + (elapsed / DAY + 1) * DAY),
        ],
    )
    .await
    .map_err(busy)?;
    if closed {
        tx.execute("DELETE FROM home_rental_requests WHERE rental=$1", &[&id])
            .await
            .map_err(busy)?;
        if !end_early {
            tx.execute(
                "UPDATE home_rentals SET predecessor=NULL,bound=$2
                 WHERE predecessor=$1 AND closed_ms IS NULL",
                &[&id, &r.get::<_, bool>(6)],
            )
            .await
            .map_err(busy)?;
        }
        tx.execute(
            "UPDATE players SET revision=revision+1 WHERE id=$1",
            &[&tenant],
        )
        .await
        .map_err(busy)?;
    }
    Ok(json!({"id":id,"closed":closed,"earned":earned,"refund":refund}))
}

async fn renew(tx: &Transaction<'_>, who: &str, input: Renewal, now: i64) -> Result<Value> {
    super::budget::require_human_for_deferred(tx, who).await?;
    let id = input.id.to_string();
    let request = Uuid::new_v4().to_string();
    if tx
        .execute(
            "INSERT INTO home_rental_requests(rental,id,version,days)
         SELECT r.id,$3,$4,$5 FROM home_rentals r JOIN home_rental_offers o USING(owner)
         WHERE r.id=$1 AND r.tenant=$2 AND r.closed_ms IS NULL AND r.predecessor IS NULL
           AND r.end_ms>$6 AND o.enabled AND o.version=$4 AND $5 BETWEEN 1 AND o.max_days
           AND NOT EXISTS (SELECT FROM home_rentals WHERE predecessor=r.id)
         ON CONFLICT(rental) DO UPDATE SET id=$3,version=$4,days=$5",
            &[&id, &who, &request, &input.version, &input.days, &now],
        )
        .await
        .map_err(busy)?
        == 0
    {
        return Err(conflict("RENEWAL_UNAVAILABLE", "租约或续租报价已变化"));
    }
    Ok(json!({"request_id":request,"rental":id,"version":input.version,"days":input.days}))
}

async fn confirm(tx: &Transaction<'_>, who: &str, input: Confirmation, now: i64) -> Result<Value> {
    let id = input.id.to_string();
    let request = input.request_id.to_string();
    let r = tx
        .query_opt(
            "SELECT r.tenant,r.end_ms,o.daily,q.days FROM home_rentals r
         JOIN home_rental_requests q ON q.rental=r.id JOIN home_rental_offers o USING(owner)
         JOIN players p ON p.id=r.tenant
         WHERE r.id=$1 AND r.owner=$2 AND q.id=$3 AND r.end_ms>$4 AND r.closed_ms IS NULL
           AND r.predecessor IS NULL AND NOT p.suspended AND o.enabled
           AND q.version=o.version AND q.days<=o.max_days
           AND NOT EXISTS (SELECT FROM home_rentals WHERE predecessor=r.id)",
            &[&id, &who, &request, &now],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("RENEWAL_UNAVAILABLE", "续租申请或报价已变化"))?;
    let tenant: &str = r.get(0);
    let start: i64 = r.get(1);
    let days = i64::from(r.get::<_, i32>(3));
    let total = i64::from(r.get::<_, i32>(2)) * days;
    let end = start + DAY * days;
    let next = Uuid::new_v4().to_string();
    entry(
        tx,
        tenant,
        &format!("rental:{next}:deposit"),
        -total,
        "续租托管",
    )
    .await?;
    tx.execute(
        "INSERT INTO home_rentals(id,owner,tenant,start_ms,end_ms,total,due_ms,predecessor)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
        &[
            &next,
            &who,
            &tenant,
            &start,
            &end,
            &total,
            &(start + DAY),
            &id,
        ],
    )
    .await
    .map_err(busy)?;
    tx.execute("DELETE FROM home_rental_requests WHERE rental=$1", &[&id])
        .await
        .map_err(busy)?;
    Ok(json!({"id":next,"start_ms":start,"end_ms":end,"total":total}))
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, a: Action) -> Result<Value> {
    let r = tx
        .query_opt(
            "SELECT revision,rental_ms() FROM players WHERE id=$1",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if a.expected_version != r.get::<_, i64>(0) {
        return Err(conflict("VERSION_CONFLICT", "请重新观察角色状态"));
    }
    let now: i64 = r.get(1);
    let mut result = match a.kind.as_str() {
        "rental.offer" => {
            let o: Offer = args(a.args)?;
            if !(0..=1_000_000).contains(&o.daily) || !(1..=30).contains(&o.max_days) {
                return Err(invalid("日租或最长租期超出范围"));
            }
            let r = tx
                .query_opt(
                    "INSERT INTO home_rental_offers(owner,daily,max_days,enabled)
                 SELECT owner,$2,$3,$4 FROM frontier_homes WHERE owner=$1
                 ON CONFLICT(owner) DO UPDATE SET daily=$2,max_days=$3,enabled=$4,
                    version=home_rental_offers.version+1 RETURNING version",
                    &[&who, &o.daily, &o.max_days, &o.enabled],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| conflict("NO_HOME", "尚未建房"))?;
            json!({"version":r.get::<_,i64>(0)})
        }
        "rental.sign" => sign(tx, who, &a.key.to_string(), args(a.args)?, now).await?,
        "rental.renew" => renew(tx, who, args(a.args)?, now).await?,
        "rental.confirm" => confirm(tx, who, args(a.args)?, now).await?,
        "rental.end" => {
            let c: Contract = args(a.args)?;
            let id = c.id.to_string();
            if !tx.query_one("SELECT EXISTS(SELECT FROM home_rentals WHERE id=$1 AND predecessor IS NULL AND (owner=$2 OR tenant=$2))",
                &[&id,&who]).await.map_err(busy)?.get::<_, bool>(0) {
                return Err(conflict("NO_RENTAL","没有可操作的租约"));
            }
            let mut result = settle(tx, &id, now, true).await?;
            if let Some(next) = tx
                .query_opt(
                    "SELECT id FROM home_rentals WHERE predecessor=$1 AND closed_ms IS NULL",
                    &[&id],
                )
                .await
                .map_err(busy)?
            {
                result["renewal"] = settle(tx, next.get(0), now, true).await?;
            }
            result
        }
        "rental.bind" => {
            let b: Bind = args(a.args)?;
            if tx
                .execute(
                    "UPDATE home_rentals r SET bound=$2 WHERE tenant=$1 AND rental_active(r,$3)",
                    &[&who, &b.bound, &now],
                )
                .await
                .map_err(busy)?
                == 0
            {
                return Err(conflict("NO_RENTAL", "没有生效中的租约"));
            }
            json!({"bound":b.bound})
        }
        _ => return Err(invalid("未知租住操作")),
    };
    let r = tx
        .query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who],
        )
        .await
        .map_err(busy)?;
    result["revision"] = json!(r.get::<_, i64>(0));
    Ok(result)
}

pub(super) fn schedule(game: Game) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(err) = tick(&game).await {
                eprintln!("frontier rentals: {}", err.1);
            }
        }
    });
}

async fn tick(game: &Game) -> Result<()> {
    let mut db = game.pool.get().await.map_err(busy)?;
    let due = db
        .query(
            "SELECT id,owner,tenant FROM home_rentals WHERE closed_ms IS NULL AND predecessor IS NULL
                        AND due_ms<=(SELECT rental_ms()) ORDER BY due_ms,id LIMIT 64",
            &[],
        )
        .await
        .map_err(busy)?;
    for r in due {
        let (id, owner, tenant): (&str, &str, &str) = (r.get(0), r.get(1), r.get(2));
        let tx = db.transaction().await.map_err(busy)?;
        let locked = tx
            .query(
                "SELECT id FROM players WHERE id IN ($1,$2) ORDER BY id FOR UPDATE SKIP LOCKED",
                &[&owner, &tenant],
            )
            .await
            .map_err(busy)?;
        if locked.len() == 2 {
            let now = tx
                .query_one("SELECT rental_ms()", &[])
                .await
                .map_err(busy)?
                .get(0);
            settle(&tx, id, now, false).await?;
        }
        tx.commit().await.map_err(busy)?;
    }
    Ok(())
}
