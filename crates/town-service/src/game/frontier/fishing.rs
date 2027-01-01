use super::{
    Action, Result, busy, conflict, invalid,
    work::{Actor, coord},
    world,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spot {
    x: i32,
    y: i32,
}

pub(super) async fn start(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let s: Spot = serde_json::from_value(a.args).map_err(|_| invalid("请提供水格坐标"))?;
    let (x, y) = (coord(s.x)?, coord(s.y)?);
    if p.x.abs_diff(x) + p.y.abs_diff(y) != 1 {
        return Err(conflict("NOT_ADJACENT", "请站在水格的正交相邻岸边"));
    }
    world::lock_area(
        tx,
        &p.world,
        (p.x.min(x), p.y.min(y)),
        (p.x.max(x), p.y.max(y)),
    )
    .await?;
    let land = world::overlays(
        tx,
        &p.world,
        (p.x.min(x), p.y.min(y)),
        (p.x.max(x), p.y.max(y)),
    )
    .await?;
    let overlay = |x, y| land.iter().find(|o| o.x == x && o.y == y);
    if !matches!(world::cell(p.seed, x, y, overlay(x, y)).tile, 3 | 4)
        || !world::natural_water(p.seed, x, y)
        || overlay(x, y).is_some_and(|o| o.farm.is_some())
        || world::cell(p.seed, p.x, p.y, overlay(p.x, p.y)).blocked
    {
        return Err(conflict("NOT_FISHABLE", "只能在可通行的岸边向天然水域钓鱼"));
    }
    let info=tx.query_one("SELECT count(*)<frontier_inventory_limit($1),
        coalesce((SELECT gather_level(worked_ms) FROM gathering_skills WHERE owner=$1 AND profession='fishing'),0),
        floor(extract(epoch FROM statement_timestamp())/7200)::int
        FROM inventory_batches WHERE owner=$1 AND (expires_at IS NULL OR expires_at>statement_timestamp())",
        &[&p.id]).await.map_err(busy)?;
    if !info.get::<_, bool>(0) {
        return Err(conflict("BAG_FULL", "背包没有足够空间"));
    }
    let weather = world::weather(p.seed as i64, info.get(2));
    let reduction = super::food::bonus(tx, p.id, "fisher_meal", 15).await?
        + 4 * info.get::<_, i32>(1)
        + if weather == "rain" { 10 } else { 0 };
    let duration = 45_000 * (100 - reduction.min(40)) / 100;
    let work_id = a.key.to_string();
    let finish:Value=tx.query_one("INSERT INTO frontier_fishing_jobs(worker,work_id,world_id,x,y,duration_ms,weather,finish_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,statement_timestamp()+$6::int*interval '1 millisecond') RETURNING to_jsonb(finish_at)",
        &[&p.id,&work_id,&p.world,&x,&y,&duration,&weather]).await.map_err(busy)?.get(0);
    Ok(
        json!({"work_id":work_id,"item":"fish","duration_ms":duration,"weather":weather,"finish_at":finish}),
    )
}

pub(super) async fn finish(tx: &Transaction<'_>, who: &str) -> Result<()> {
    let Some(r) = tx
        .query_opt(
            "SELECT j.work_id,j.duration_ms,p.world_id=j.world_id AND p.inside IS NULL
        AND abs(p.x-j.x)+abs(p.y-j.y)=1 FROM frontier_fishing_jobs j JOIN players p ON p.id=j.worker
        WHERE j.worker=$1 AND j.finish_at<=statement_timestamp()",
            &[&who],
        )
        .await
        .map_err(busy)?
    else {
        return Ok(());
    };
    let key: &str = r.get(0);
    let duration = i64::from(r.get::<_, i32>(1));
    if r.get::<_, bool>(2) {
        let batch=tx.execute("INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key)
            SELECT work_id,worker,'fish',1,finish_at,finish_at+interval '6 hours',work_id
            FROM frontier_fishing_jobs WHERE worker=$1 AND finish_at+interval '6 hours'>statement_timestamp()
            AND (SELECT count(*) FROM inventory_batches WHERE owner=$1 AND (expires_at IS NULL OR expires_at>statement_timestamp()))<frontier_inventory_limit($1)", &[&who]).await.map_err(busy)?;
        if batch == 0
            && tx
                .query_one(
                    "SELECT finish_at+interval '6 hours'>statement_timestamp()
            FROM frontier_fishing_jobs WHERE worker=$1",
                    &[&who],
                )
                .await
                .map_err(busy)?
                .get::<_, bool>(0)
        {
            return Ok(());
        }
        if batch == 1 {
            tx.execute("UPDATE field_trips SET gains=jsonb_set(gains,'{fish}',to_jsonb(coalesce((gains->>'fish')::int,0)+1)),job=NULL,wake=now() WHERE owner=$1 AND job=$2 AND status='running'", &[&who,&key]).await.map_err(busy)?;
            tx.execute("INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$2,'fish',1)", &[&who,&key]).await.map_err(busy)?;
        }
        tx.execute("INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,'fishing',$2)
            ON CONFLICT(owner,profession) DO UPDATE SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms", &[&who,&duration]).await.map_err(busy)?;
    }
    tx.execute("DELETE FROM frontier_fishing_jobs WHERE worker=$1", &[&who])
        .await
        .map_err(busy)?;
    tx.execute(
        "UPDATE players SET revision=revision+1 WHERE id=$1",
        &[&who],
    )
    .await
    .map_err(busy)?;
    Ok(())
}
