use super::{Action, Game, Reply, Result, busy, conflict, invalid, market, world};
use axum::{Json, extract::State, http::HeaderMap};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) async fn read(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    let row = player(&tx, &p.id).await?;
    let (w, x, y, out): (&str, i32, i32, bool) = (row.get(0), row.get(1), row.get(2), row.get(4));
    let venue = if !out {
        None
    } else if let Some(t) = world::tower(x, y) {
        Some(t.to_owned())
    } else {
        super::village_market::nearby(&tx, w, x, y).await?
    };
    let data: Value = tx.query_one("SELECT jsonb_build_object('venue_id',$3::text,'revision',$4::bigint,
        'available',coalesce((SELECT jsonb_agg(to_jsonb(o) ORDER BY close_at,id) FROM (SELECT id,recipe,plan_id,runs,fee,owner,deadline,close_at
           FROM frontier_commissions WHERE world_id=$2 AND venue_id=$3 AND status='open' AND close_at>statement_timestamp()
           AND owner<>$1 AND NOT EXISTS(SELECT FROM relations r WHERE r.status='blocked'
             AND ((r.player=$1 AND r.other=owner) OR (r.other=$1 AND r.player=owner))) ORDER BY close_at,id LIMIT 64) o),'[]'),
        'mine',coalesce((SELECT jsonb_agg(to_jsonb(o) ORDER BY deadline DESC,id) FROM (SELECT id,recipe,plan_id,runs,fee,owner,worker,venue_id,
           deadline,close_at,finishes_at,claimed_at,status FROM frontier_commissions WHERE owner=$1 OR worker=$1
           ORDER BY (status IN ('open','running') OR (owner=$1 AND claimed_at IS NULL)) DESC,deadline DESC,id LIMIT 128) o),'[]'),
        'income',(SELECT jsonb_build_object('earned',bounty_earned($1,t.at),
            'reserved',frontier_income_reserved($1,t.at),'cap',economy.bounty_cap)
            FROM (SELECT clock_timestamp() AS at) t CROSS JOIN economy))",
        &[&p.id,&w,&venue,&row.get::<_,i64>(3)]).await.map_err(busy)?.get(0);
    tx.commit().await.map_err(busy)?;
    Ok(Json(data))
}

// The help feed projects the order itself; it cannot drift from escrow state.
pub(super) async fn help(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    let row = player(&tx, &p.id).await?;
    let w: &str = row.get(0);
    let mut posts: Value = tx
        .query_one(
            include_str!("commission_help.sql"),
            &[&p.id, &w, &super::CENTER],
        )
        .await
        .map_err(busy)?
        .get(0);
    if let Some(posts) = posts.as_array_mut() {
        let towers = world::destinations();
        for post in posts.iter_mut() {
            if let Some(tower) = towers
                .as_array()
                .into_iter()
                .flatten()
                .find(|t| t["id"] == post["venue_id"])
            {
                post["location"] = json!({"name":tower["name"],"x":tower["x"],"y":tower["y"]});
            }
        }
        let bounties = tx
            .query(
                "SELECT jsonb_build_object('type','bounty','id',m.id,'sender',m.sender,
                   'display_name',owner.display_name,'body',m.body,'reward',m.reward,
                   'worker',m.worker,'worker_name',worker.display_name,'created_at',m.created_at)
                 FROM posts m JOIN players owner ON owner.id=m.sender
                 LEFT JOIN players worker ON worker.id=m.worker
                 WHERE m.channel='help' AND m.reward>0 AND NOT m.closed
                   AND owner.world_id=$2
                   AND (m.sender=$1 OR m.worker=$1 OR NOT EXISTS(
                     SELECT FROM relations r WHERE r.status='blocked'
                       AND ((r.player=$1 AND r.other IN (m.sender,m.worker))
                         OR (r.other=$1 AND r.player IN (m.sender,m.worker)))))
                 ORDER BY m.created_at DESC,m.id DESC LIMIT 32",
                &[&p.id, &w],
            )
            .await
            .map_err(busy)?;
        posts.extend(bounties.into_iter().map(|row| row.get::<_, Value>(0)));
    }
    tx.commit().await.map_err(busy)?;
    Ok(Json(json!({"posts":posts})))
}

async fn player(tx: &Transaction<'_>, who: &str) -> Result<tokio_postgres::Row> {
    tx.query_opt(
        "SELECT world_id,x,y,revision,inside IS NULL FROM players WHERE id=$1",
        &[&who],
    )
    .await
    .map_err(busy)?
    .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    venue_id: String,
    recipe: Option<String>,
    plan_id: Option<String>,
    runs: i32,
    fee: i32,
    deadline_seconds: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    id: Uuid,
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, a: Action) -> Result<Value> {
    let player = player(tx, who).await?;
    if player.get::<_, i64>(3) != a.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }
    let w: &str = player.get(0);
    let key = a.key.to_string();
    let id = if a.kind == "commission.publish" {
        let p: Publish = serde_json::from_value(a.args)
            .map_err(|_| invalid("请指定工作台、配方、次数、工费和期限"))?;
        market::require_order_venue(
            tx,
            w,
            player.get(1),
            player.get(2),
            player.get(4),
            &p.venue_id,
        )
        .await?;
        publish(tx, who, w, &key, p).await?;
        key.clone()
    } else {
        let p: Order = serde_json::from_value(a.args).map_err(|_| invalid("请指定代工单编号"))?;
        let id = p.id.to_string();
        let row=tx.query_opt("SELECT venue_id,owner,worker,status FROM frontier_commissions WHERE id=$1 AND world_id=$2 FOR UPDATE", &[&id,&w])
            .await.map_err(busy)?.ok_or_else(unavailable)?;
        let owner: &str = row.get(1);
        let status: &str = row.get(3);
        market::require_order_venue(
            tx,
            w,
            player.get(1),
            player.get(2),
            player.get(4),
            row.get(0),
        )
        .await?;
        match a.kind.as_str() {
            "commission.accept" if owner != who && status == "open" => {
                if tx
                    .query_one(
                        "SELECT EXISTS(SELECT FROM relations WHERE status='blocked' AND
                    ((player=$1 AND other=$2) OR (player=$2 AND other=$1)))",
                        &[&who, &owner],
                    )
                    .await
                    .map_err(busy)?
                    .get::<_, bool>(0)
                {
                    return Err(unavailable());
                }
                accept(tx, who, &id).await?;
            }
            "commission.cancel" if owner == who && status == "open" => refund(tx, who, &id).await?,
            "commission.claim" if owner == who && matches!(status, "done" | "refunded") => {
                claim(tx, who, &id, &key, status).await?
            }
            _ => return Err(unavailable()),
        }
        id
    };
    let revision: i64 = tx
        .query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get(0);
    Ok(json!({"id":id,"revision":revision}))
}

fn unavailable() -> super::ApiError {
    conflict("COMMISSION_UNAVAILABLE", "当前不能办理这笔代工单")
}

async fn publish(tx: &Transaction<'_>, who: &str, world: &str, id: &str, p: Publish) -> Result<()> {
    if !(1..=20).contains(&p.runs)
        || !(1..=1_000_000).contains(&p.fee)
        || !(60..=604800).contains(&p.deadline_seconds)
        || p.recipe.is_some() == p.plan_id.is_some()
    {
        return Err(invalid(
            "须指定单道配方或制造计划之一；批次为 1 至 20，工费须为正，截止须在 1 分钟至 7 天内",
        ));
    }
    if tx
        .query_one(
            "SELECT count(*)>=32 FROM frontier_commissions WHERE owner=$1 AND claimed_at IS NULL AND (status IN ('open','running')
        OR (status='done' AND (shelf_hours IS NULL OR finishes_at+make_interval(hours=>shelf_hours)>statement_timestamp()))
        OR (status='refunded' AND EXISTS(SELECT FROM frontier_commission_materials m WHERE m.commission=frontier_commissions.id
            AND (expires_at IS NULL OR expires_at>statement_timestamp()))))",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get::<_, bool>(0)
    {
        return Err(conflict(
            "COMMISSION_LIMIT",
            "请先领取已有代工单的产物或退料",
        ));
    }
    let (
        output,
        duration_ms,
        shelf_hours,
        materials,
        plan_snapshot,
        plan_id,
        must_finish_before_expiry,
        material_freshness_guard_ms,
    ) = if let Some(recipe) = p.recipe.as_deref() {
        let row = tx
            .query_opt(
                "SELECT ingredient,quantity,minutes,shelf_hours
                     FROM frontier_processing_recipes WHERE item=$1
                       AND profession='processing' AND second_ingredient IS NULL",
                &[&recipe],
            )
            .await
            .map_err(busy)?
            .ok_or_else(|| invalid("单道代工仅支持基础加工配方"))?;
        let duration_ms = i64::from(row.get::<_, i32>(2))
            .checked_mul(60_000)
            .and_then(|ms| ms.checked_mul(i64::from(p.runs)))
            .ok_or_else(|| invalid("计划时长超限"))?;
        let materials = BTreeMap::from([(
            row.get::<_, String>(0),
            row.get::<_, i32>(1)
                .checked_mul(p.runs)
                .ok_or_else(|| invalid("原料数量超限"))?,
        )]);
        (
            recipe.to_owned(),
            duration_ms,
            row.get(3),
            materials,
            None,
            None,
            true,
            duration_ms,
        )
    } else {
        let plan_id = p.plan_id.as_deref().expect("exclusive plan or recipe");
        let expanded = super::production::expand(tx, who, plan_id, p.runs).await?;
        if expanded.base_duration_ms <= 0 {
            return Err(invalid("制造计划没有可执行工序"));
        }
        let snapshot = json!({
            "steps":expanded.steps.iter().map(|step| json!({
                "recipe":step.recipe,"profession":step.profession,"runs":step.runs,
                "base_duration_ms":step.base_duration_ms
            })).collect::<Vec<_>>()
        });
        (
            expanded.output,
            expanded.base_duration_ms,
            expanded.shelf_hours,
            expanded.raw,
            Some(snapshot),
            Some(plan_id.to_owned()),
            true,
            expanded.freshness_guard_ms,
        )
    };
    if duration_ms <= 0 || duration_ms > i64::from(p.deadline_seconds) * 1000 {
        return Err(invalid("截止时间不足以完成该制造计划"));
    }
    let duration_ms_i32 = i32::try_from(duration_ms).map_err(|_| invalid("计划时长超限"))?;
    tx.execute(
        "INSERT INTO frontier_commissions
            (id,owner,world_id,venue_id,recipe,plan_id,plan_snapshot,runs,fee,duration_ms,
             shelf_hours,deadline,close_at)
         SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,t,
           CASE WHEN $12 THEN t-$10::integer*interval '1 millisecond' ELSE t END
         FROM (SELECT statement_timestamp()+make_interval(secs=>$13::int) t) q",
        &[
            &id,
            &who,
            &world,
            &p.venue_id,
            &output,
            &plan_id,
            &plan_snapshot,
            &p.runs,
            &p.fee,
            &duration_ms_i32,
            &shelf_hours,
            &must_finish_before_expiry,
            &p.deadline_seconds,
        ],
    )
    .await
    .map_err(busy)?;
    for (item, quantity) in materials {
        escrow_materials(tx, who, id, &item, quantity, material_freshness_guard_ms).await?;
    }
    tx.execute(
        "UPDATE frontier_commissions SET close_at=least(close_at,
           coalesce((SELECT min(expires_at) FROM frontier_commission_materials
                     WHERE commission=$1 AND expires_at IS NOT NULL)
                    - CASE WHEN $2 THEN duration_ms::bigint*interval '1 millisecond'
                           ELSE interval '0' END,close_at))
         WHERE id=$1",
        &[&id, &must_finish_before_expiry],
    )
    .await
    .map_err(busy)?;
    if tx
        .query_one(
            "SELECT close_at<=statement_timestamp() FROM frontier_commissions WHERE id=$1",
            &[&id],
        )
        .await
        .map_err(busy)?
        .get::<_, bool>(0)
    {
        return Err(conflict(
            "COMMISSION_FRESHNESS",
            "原料保鲜期不足以等待并完成该制造计划",
        ));
    }
    super::orders::wallet(
        tx,
        who,
        &format!("commission:{id}:reserve"),
        -i64::from(p.fee),
        0,
        "代工托管",
    )
    .await?;
    super::budget::hold(tx, "commission", id, who, i64::from(p.fee)).await?;
    Ok(())
}

async fn escrow_materials(
    tx: &Transaction<'_>,
    who: &str,
    commission: &str,
    item: &str,
    mut remaining: i32,
    freshness_guard_ms: i64,
) -> Result<()> {
    for batch in tx
        .query(
            "SELECT id,quantity FROM inventory_batches WHERE owner=$1 AND item=$2
             AND (expires_at IS NULL OR expires_at>statement_timestamp())
             AND (expires_at IS NULL OR expires_at>
               statement_timestamp()+$3::bigint*interval '1 millisecond')
             ORDER BY expires_at,created_at,id FOR UPDATE",
            &[&who, &item, &freshness_guard_ms],
        )
        .await
        .map_err(busy)?
    {
        if remaining == 0 {
            break;
        }
        let batch_id: &str = batch.get(0);
        let quantity: i32 = batch.get(1);
        let take = remaining.min(quantity);
        tx.execute(
            "INSERT INTO frontier_commission_materials
             SELECT $1,id,item,$3,created_at,expires_at,cook_level
             FROM inventory_batches WHERE id=$2",
            &[&commission, &batch_id, &take],
        )
        .await
        .map_err(busy)?;
        if take == quantity {
            tx.execute("DELETE FROM inventory_batches WHERE id=$1", &[&batch_id])
                .await
                .map_err(busy)?;
        } else {
            tx.execute(
                "UPDATE inventory_batches SET quantity=quantity-$2 WHERE id=$1",
                &[&batch_id, &take],
            )
            .await
            .map_err(busy)?;
        }
        super::orders::material(tx, who, commission, batch_id, item, -take).await?;
        remaining -= take;
    }
    if remaining != 0 {
        return Err(conflict("MATERIALS_REQUIRED", "可用原料不足"));
    }
    Ok(())
}

async fn accept(tx: &Transaction<'_>, who: &str, id: &str) -> Result<()> {
    super::processing::require_idle(tx, who).await?;
    let commission = tx
        .query_opt(
            "SELECT duration_ms,plan_snapshot FROM frontier_commissions WHERE id=$1 FOR UPDATE",
            &[&id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(unavailable)?;
    let mut plan_snapshot: Option<Value> = commission.get(1);
    let mut duration_ms = i64::from(commission.get::<_, i32>(0));
    if let Some(snapshot) = &mut plan_snapshot {
        let steps = snapshot
            .get_mut("steps")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| invalid("代工制造计划快照无效"))?;
        let mut levels = BTreeMap::<String, i32>::new();
        duration_ms = 0;
        for step in steps {
            let profession = step["profession"]
                .as_str()
                .ok_or_else(|| invalid("代工工序职业快照无效"))?
                .to_owned();
            let base_ms = step["base_duration_ms"]
                .as_i64()
                .filter(|ms| *ms > 0)
                .ok_or_else(|| invalid("代工工序时长快照无效"))?;
            let level = if let Some(level) = levels.get(&profession) {
                *level
            } else {
                let level: i32 = tx
                    .query_one(
                        "SELECT coalesce((SELECT gather_level(worked_ms) FROM gathering_skills
                         WHERE owner=$1 AND profession=$2),0)",
                        &[&who, &profession],
                    )
                    .await
                    .map_err(busy)?
                    .get(0);
                levels.insert(profession.clone(), level);
                level
            };
            let reduction = if profession == "cooking" {
                0
            } else {
                4 * level.min(5)
            };
            let step_ms = base_ms * i64::from(100 - reduction) / 100;
            duration_ms = duration_ms
                .checked_add(step_ms)
                .ok_or_else(|| invalid("代工计划时长超限"))?;
            step["level"] = json!(level);
            step["duration_ms"] = json!(step_ms);
        }
    } else {
        let level: i32 = tx
            .query_one(
                "SELECT coalesce((SELECT gather_level(worked_ms) FROM gathering_skills
                 WHERE owner=$1 AND profession='processing'),0)",
                &[&who],
            )
            .await
            .map_err(busy)?
            .get(0);
        duration_ms = duration_ms * i64::from(100 - 4 * level.min(5)) / 100;
    }
    if duration_ms <= 0 {
        return Err(invalid("代工计划时长无效"));
    }
    let duration_ms_i32 = i32::try_from(duration_ms).map_err(|_| invalid("代工计划时长超限"))?;
    let output_cook_level = plan_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.get("steps"))
        .and_then(Value::as_array)
        .and_then(|steps| steps.last())
        .filter(|step| step["profession"].as_str() == Some("cooking"))
        .and_then(|step| step["level"].as_i64())
        .and_then(|level| i32::try_from(level).ok());
    let r = tx
        .query_opt(
            "WITH timing AS (
               SELECT statement_timestamp()+$3::integer*interval '1 millisecond' AS done
             )
             UPDATE frontier_commissions c
             SET status='running',worker=$2,finishes_at=t.done,duration_ms=$3,
                 plan_snapshot=coalesce($4,plan_snapshot),
                 output_cook_level=CASE
                   WHEN $4 IS NULL THEN c.output_cook_level
                   WHEN $5::int IS NULL THEN NULL
                   ELSE $5::int
                 END
             FROM timing t
             WHERE c.id=$1 AND c.status='open' AND c.close_at>statement_timestamp()
               AND t.done<=c.deadline
             RETURNING c.fee,bounty_earned($2,t.done),to_jsonb(t.done)",
            &[
                &id,
                &who,
                &duration_ms_i32,
                &plan_snapshot,
                &output_cook_level,
            ],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("COMMISSION_DEADLINE", "原料已过期或剩余时间不足"))?;
    let done: Value = r.get(2);
    let cap: i64 = tx
        .query_one("SELECT bounty_cap FROM economy", &[])
        .await
        .map_err(busy)?
        .get::<_, i32>(0)
        .into();
    let reserved:i64=tx.query_one("SELECT coalesce(sum(fee),0)::bigint FROM frontier_commissions WHERE worker=$1 AND status='running'
        AND (finishes_at AT TIME ZONE 'Asia/Shanghai')::date=($2::text::timestamptz AT TIME ZONE 'Asia/Shanghai')::date",
        &[&who,&done.as_str().unwrap_or_default()]).await.map_err(busy)?.get(0);
    if r.get::<_, i64>(1) + reserved > cap {
        return Err(conflict(
            "COMMISSION_CAP",
            "预计完工日的悬赏与代工收入额度不足",
        ));
    }
    Ok(())
}

async fn refund(tx: &Transaction<'_>, who: &str, id: &str) -> Result<()> {
    let fee: i32 = tx
        .query_one(
            "UPDATE frontier_commissions SET status='refunded' WHERE id=$1 RETURNING fee",
            &[&id],
        )
        .await
        .map_err(busy)?
        .get(0);
    super::orders::wallet(
        tx,
        who,
        &format!("commission:{id}:refund"),
        fee.into(),
        0,
        "代工退款",
    )
    .await?;
    super::budget::close(tx, "commission", id, false).await?;
    Ok(())
}

async fn claim(tx: &Transaction<'_>, who: &str, id: &str, key: &str, status: &str) -> Result<()> {
    if tx.execute("UPDATE frontier_commissions SET claimed_at=statement_timestamp() WHERE id=$1 AND claimed_at IS NULL", &[&id]).await.map_err(busy)?!=1 {return Err(unavailable());}
    let sql = if status == "done" {
        "SELECT recipe,least(10,runs-n),finishes_at,finishes_at+make_interval(hours=>shelf_hours),
            output_cook_level,NULL::integer FROM frontier_commissions
         CROSS JOIN LATERAL generate_series(0,runs-1,10) n WHERE id=$1"
    } else {
        "SELECT item,quantity,created_at,expires_at,cook_level,NULL::integer
         FROM frontier_commission_materials WHERE commission=$1 ORDER BY original_batch"
    };
    let rows=tx.query(&format!("SELECT item,quantity,to_jsonb(created),to_jsonb(expiry),cook_level,output_cook_level FROM ({sql}) AS q(item,quantity,created,expiry,cook_level,output_cook_level)
        WHERE expiry IS NULL OR expiry>statement_timestamp()"), &[&id]).await.map_err(busy)?;
    let (count, capacity): (i64, i32) = tx
        .query_one(
            "SELECT count(*),frontier_inventory_limit($1) FROM inventory_batches
         WHERE owner=$1 AND (expires_at IS NULL OR expires_at>statement_timestamp())",
            &[&who],
        )
        .await
        .map_err(busy)
        .map(|row| (row.get(0), row.get(1)))?;
    if count + rows.len() as i64 > i64::from(capacity) {
        return Err(conflict("INVENTORY_FULL", "背包空间不足"));
    }
    for r in rows {
        let batch = Uuid::new_v4().to_string();
        let item: &str = r.get(0);
        let qty: i32 = r.get(1);
        let created: Value = r.get(2);
        let expiry: Option<Value> = r.get(3);
        let cook_level: Option<i32> = r.get(4);
        let output_cook_level: Option<i32> = r.get(5);
        tx.execute("INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key,cook_level)
            VALUES($1,$2,$3,$4,$5::text::timestamptz,$6::text::timestamptz,$7,
                   coalesce($8::integer,$9::integer))",
            &[&batch,&who,&item,&qty,&created.as_str(),&expiry.as_ref().and_then(Value::as_str),&id,&cook_level,&output_cook_level]).await.map_err(busy)?;
        super::orders::material(tx, who, key, &batch, item, qty).await?;
    }
    Ok(())
}

pub(super) async fn finish(tx: &Transaction<'_>, who: &str) -> Result<()> {
    if let Some(r) = tx
        .query_opt(
            "UPDATE frontier_commissions SET status='done'
             WHERE worker=$1 AND status='running' AND finishes_at<=statement_timestamp()
             RETURNING id,fee,duration_ms,to_jsonb(finishes_at),plan_snapshot",
            &[&who],
        )
        .await
        .map_err(busy)?
    {
        let id: &str = r.get(0);
        let fee = i64::from(r.get::<_, i32>(1));
        super::budget::close(tx, "commission", id, true).await?;
        let at: Value = r.get(3);
        let balance: i64 = tx
            .query_one(
                "UPDATE players SET balance=balance+$2,revision=revision+1
                 WHERE id=$1 RETURNING balance",
                &[&who, &fee],
            )
            .await
            .map_err(busy)?
            .get(0);
        tx.execute(
            "INSERT INTO ledger(player,key,delta,balance,reason,at)
             VALUES($1,$2,$3,$4,'完成代工',$5::text::timestamptz)",
            &[
                &who,
                &format!("commission:{id}:pay"),
                &fee,
                &balance,
                &at.as_str(),
            ],
        )
        .await
        .map_err(busy)?;
        let plan_snapshot: Option<Value> = r.get(4);
        if let Some(snapshot) = plan_snapshot {
            let mut duration_by_profession = BTreeMap::<String, i64>::new();
            for step in snapshot
                .get("steps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let (Some(profession), Some(duration_ms)) =
                    (step["profession"].as_str(), step["duration_ms"].as_i64())
                {
                    *duration_by_profession
                        .entry(profession.to_owned())
                        .or_default() += duration_ms;
                }
            }
            for (profession, duration_ms) in duration_by_profession {
                tx.execute(
                    "INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,$2,$3)
                     ON CONFLICT(owner,profession) DO UPDATE
                       SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms",
                    &[&who, &profession, &duration_ms],
                )
                .await
                .map_err(busy)?;
            }
        } else {
            let duration_ms = i64::from(r.get::<_, i32>(2));
            tx.execute(
                "INSERT INTO gathering_skills(owner,profession,worked_ms)
                 VALUES($1,'processing',$2)
                 ON CONFLICT(owner,profession) DO UPDATE
                   SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms",
                &[&who, &duration_ms],
            )
            .await
            .map_err(busy)?;
        }
    }
    for r in tx.query("SELECT id FROM frontier_commissions WHERE owner=$1 AND status='open' AND close_at<=statement_timestamp() FOR UPDATE", &[&who]).await.map_err(busy)? {
        refund(tx,who,r.get(0)).await?;
    }
    Ok(())
}
