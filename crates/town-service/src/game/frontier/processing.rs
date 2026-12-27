use super::{Action, Game, Reply, Result, busy, conflict, invalid, market, world};
use axum::{Json, extract::State, http::HeaderMap};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) async fn read(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    finish(&tx, &p.id).await?;
    let r = tx
        .query_opt(
            "SELECT world_id,x,y,revision FROM players WHERE id=$1 AND inside IS NULL",
            &[&p.id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    let venue = match world::tower(r.get(1), r.get(2)) {
        Some(tower) => Some(tower.to_string()),
        None => super::village_market::nearby(&tx, r.get(0), r.get(1), r.get(2)).await?,
    };
    let data: Value = tx
        .query_one(
            "SELECT jsonb_build_object('recipes',
        (SELECT jsonb_agg(to_jsonb(r) ORDER BY r.item) FROM frontier_processing_recipes r
          WHERE r.profession IN ('processing','cooking')),
        'jobs',coalesce((SELECT jsonb_agg(to_jsonb(j) ORDER BY j.finishes_at DESC,j.id) FROM (
          SELECT id,world_id,venue_id,item,duration_ms,finishes_at,expires_at,
            CASE WHEN NOT settled THEN 'running' ELSE 'ready' END AS status
          FROM frontier_processing_jobs WHERE owner=$1 AND claimed_at IS NULL
          AND (expires_at IS NULL OR expires_at>statement_timestamp())
          ORDER BY settled,finishes_at DESC,id LIMIT 64) j),'[]'::jsonb))",
            &[&p.id],
        )
        .await
        .map_err(busy)?
        .get(0);
    let mut data = data;
    data["venue_id"] = json!(venue);
    data["revision"] = json!(r.get::<_, i64>(3));
    tx.commit().await.map_err(busy)?;
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    venue_id: String,
    recipe: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    venue_id: String,
    job_id: Uuid,
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, a: Action) -> Result<Value> {
    let row = tx
        .query_opt(
            "SELECT world_id,x,y,revision FROM players WHERE id=$1 AND inside IS NULL",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if row.get::<_, i64>(3) != a.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }
    let (world, x, y): (&str, i32, i32) = (row.get(0), row.get(1), row.get(2));
    let key = a.key.to_string();
    let mut data = match a.kind.as_str() {
        "processing.start" => {
            let s: Start =
                serde_json::from_value(a.args).map_err(|_| invalid("请指定工作台和配方"))?;
            market::require_order_venue(tx, world, x, y, true, &s.venue_id).await?;
            require_idle(tx, who).await?;
            if tx.query_one("SELECT count(*)>=64 FROM frontier_processing_jobs WHERE owner=$1 AND claimed_at IS NULL
                AND (expires_at IS NULL OR expires_at>statement_timestamp())", &[&who]).await.map_err(busy)?.get::<_,bool>(0) {
                return Err(conflict("PROCESSING_FULL","请先领取已完成的成品"));
            }
            let rec=tx.query_opt("SELECT ingredient,quantity,minutes,shelf_hours,second_ingredient,cooked FROM frontier_processing_recipes
                WHERE item=$1 AND profession IN ('processing','cooking')",
                &[&s.recipe]).await.map_err(busy)?.ok_or_else(||invalid("未知加工配方"))?;
            let ingredient: &str = rec.get(0);
            let qty: i32 = rec.get(1);
            let cooked: bool = rec.get(5);
            let profession = if cooked { "cooking" } else { "processing" };
            let level:i32=tx.query_one("SELECT coalesce((SELECT gather_level(worked_ms) FROM gathering_skills WHERE owner=$1 AND profession=$2),0)",
                &[&who,&profession]).await.map_err(busy)?.get(0);
            let duration =
                rec.get::<_, i32>(2) * 60_000 * (100 - if cooked { 0 } else { 4 * level }) / 100;
            super::home::spend(tx, who, &key, ingredient, qty).await?;
            if let Some(second) = rec.get::<_, Option<&str>>(4) {
                super::home::spend(tx, who, &key, second, 1).await?;
            }
            let cook_level = cooked.then_some(level);
            let shelf: Option<i32> = rec.get(3);
            let finish:Value=tx.query_one("INSERT INTO frontier_processing_jobs(id,owner,world_id,venue_id,item,duration_ms,finishes_at,expires_at,cook_level)
                SELECT $1,$2,$3,$4,$5,$6,t,t+make_interval(hours=>$7),$8 FROM
                (SELECT statement_timestamp()+$6::int*interval '1 millisecond' AS t) q RETURNING to_jsonb(finishes_at)",
                &[&key,&who,&world,&s.venue_id,&s.recipe,&duration,&shelf,&cook_level]).await.map_err(busy)?.get(0);
            json!({"id":key,"item":s.recipe,"duration_ms":duration,"finishes_at":finish})
        }
        "processing.claim" => {
            let s: Claim =
                serde_json::from_value(a.args).map_err(|_| invalid("请指定原工作台和加工编号"))?;
            market::require_order_venue(tx, world, x, y, true, &s.venue_id).await?;
            let job = s.job_id.to_string();
            let r=tx.query_opt("UPDATE frontier_processing_jobs SET claimed_at=statement_timestamp()
                WHERE id=$1 AND owner=$2 AND world_id=$3 AND venue_id=$4 AND settled AND claimed_at IS NULL
                AND (expires_at IS NULL OR expires_at>statement_timestamp()) RETURNING item",
                &[&job,&who,&world,&s.venue_id]).await.map_err(busy)?.ok_or_else(||conflict("PROCESSING_UNAVAILABLE","原工作台没有可领取的该成品"))?;
            let item: &str = r.get(0);
            let batch = Uuid::new_v4().to_string();
            if tx.execute("INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key,cook_level)
                SELECT $2,owner,item,1,finishes_at,expires_at,id,cook_level FROM frontier_processing_jobs WHERE id=$1 AND owner=$3
                AND (expires_at IS NULL OR expires_at>statement_timestamp())
                AND (SELECT count(*) FROM inventory_batches WHERE owner=$3 AND (expires_at IS NULL OR expires_at>statement_timestamp()))<frontier_inventory_limit($3)",
                &[&job,&batch,&who]).await.map_err(busy)?!=1 {return Err(conflict("PROCESSING_CLAIM_BLOCKED","背包已满或成品已过期"));}
            tx.execute(
                "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,1)",
                &[&who, &key, &batch, &item],
            )
            .await
            .map_err(busy)?;
            json!({"id":job,"batch_id":batch,"item":item,"quantity":1})
        }
        _ => return Err(invalid("未知加工操作")),
    };
    data["revision"] = json!(
        tx.query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who]
        )
        .await
        .map_err(busy)?
        .get::<_, i64>(0)
    );
    Ok(data)
}

pub(super) async fn finish(tx: &Transaction<'_>, who: &str) -> Result<()> {
    // The caller owns the resident row, so settlement and claiming cannot race.
    if let Some(r) = tx
        .query_opt(
            "UPDATE frontier_processing_jobs SET settled=true WHERE owner=$1 AND NOT settled
        AND finishes_at<=statement_timestamp() RETURNING duration_ms,cook_level IS NOT NULL",
            &[&who],
        )
        .await
        .map_err(busy)?
    {
        let ms = i64::from(r.get::<_, i32>(0));
        tx.execute("INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,$3,$2)
            ON CONFLICT(owner,profession) DO UPDATE SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms", &[&who,&ms,&if r.get::<_,bool>(1) {"cooking"} else {"processing"}]).await.map_err(busy)?;
    }
    Ok(())
}

pub(super) async fn require_idle(tx: &Transaction<'_>, who: &str) -> Result<()> {
    if tx
        .query_one(
            "SELECT EXISTS(SELECT FROM frontier_processing_jobs WHERE owner=$1 AND NOT settled
        UNION ALL SELECT FROM frontier_commissions WHERE worker=$1 AND status='running'
        UNION ALL SELECT FROM frontier_production_jobs WHERE owner=$1 AND NOT settled)",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get::<_, bool>(0)
    {
        return Err(conflict("PROCESSING_BUSY", "已有一项加工正在进行"));
    }
    Ok(())
}
