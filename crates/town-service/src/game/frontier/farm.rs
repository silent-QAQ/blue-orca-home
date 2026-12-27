//! Frontier farming. Construction is a single on-site job; plants keep growing
//! independently of the resident, loaded chunks and background polling rate.
use super::{
    Action, Game, Reply, Result, busy, conflict, invalid,
    work::{Actor, coord},
    world,
};
use axum::{Json, extract::State, http::HeaderMap};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

mod growth;
mod water;
use growth::Plant;
use water::{Network, Plot};

type Point = (i32, i32);

fn neighbours((x, y): Point) -> [Point; 4] {
    [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
}

pub(super) async fn catalogue(State(g): State<Game>, h: HeaderMap) -> Reply {
    g.player(&h).await?;
    let r = g
        .pool
        .get()
        .await
        .map_err(busy)?
        .query_one(
            r#"SELECT to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
        jsonb_agg(jsonb_build_object(
        'id',id,'name',crop_name,'wet',wet,'version',crop_version,'seed_coins',seed,
        'grow_ms',seconds::bigint*1000,'shelf_ms',shelf::bigint*1000) ORDER BY id) FROM prices"#,
            &[],
        )
        .await
        .map_err(busy)?;
    Ok(Json(
        json!({"server_time":r.get::<_,String>(0),"rules_version":"4.2",
            "crops":r.get::<_,Value>(1),"till_ms":180000,"ditch_ms":60000}),
    ))
}

pub(super) fn describe(data: &mut Value, seed: i64, now: i64) -> Result<()> {
    for field in data["fields"].as_array_mut().ok_or_else(|| busy(()))? {
        if !field["plant"].is_null() {
            let wet = field["wet"].as_bool().ok_or_else(|| busy(()))?;
            let mut plant: Plant = serde_json::from_value(field["plant"].take()).map_err(busy)?;
            plant.advance(seed, wet, now);
            field["plant"] = plant.describe(wet);
        }
    }
    Ok(())
}

pub(super) fn task_projection(plant: Value, seed: i64, wet: bool, now: i64) -> Result<Value> {
    let mut plant: Plant = serde_json::from_value(plant).map_err(busy)?;
    plant.advance(seed, wet, now);
    Ok(plant.describe(wet))
}

pub(super) async fn finish(tx: &Transaction<'_>, id: &str) -> Result<()> {
    if let Some(row) = tx
        .query_opt(
            "SELECT f.world_id,w.seed,f.x,f.y FROM farm_cells f JOIN worlds w ON w.id=f.world_id
        WHERE f.owner=$1 AND job IS NOT NULL AND finish_at<=clock_timestamp()",
            &[&id],
        )
        .await
        .map_err(busy)?
    {
        Network::load(tx, row.get(0), row.get(1), (row.get(2), row.get(3))).await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    x: i32,
    y: i32,
    crop: Option<i16>,
    crop_version: Option<i64>,
}

fn water_conflict(count: usize) -> super::ApiError {
    conflict(
        "WATER_CONFLICT",
        &format!("会使其他居民的 {count} 格作物停止生长"),
    )
}

pub(super) async fn apply(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let target: Target = serde_json::from_value(a.args).map_err(|_| invalid("田地操作参数无效"))?;
    let pos = (coord(target.x)?, coord(target.y)?);
    if p.x.abs_diff(pos.0) + p.y.abs_diff(pos.1) > 1 {
        return Err(conflict("NOT_ADJACENT", "请走到田地上或正交相邻格"));
    }
    let kind = a.kind.as_str();
    if kind != "farm.sow" && (target.crop.is_some() || target.crop_version.is_some()) {
        return Err(invalid("只有播种需要种子参数"));
    }
    if world::protected(pos.0, pos.1) {
        return Err(conflict("PROTECTED", "传送塔保护区内不能耕作"));
    }
    let lo = ((pos.0 - 1).max(0), (pos.1 - 1).max(0));
    let hi = (
        (pos.0 + 1).min(crate::WORLD_SIZE - 1),
        (pos.1 + 1).min(crate::WORLD_SIZE - 1),
    );
    world::lock_area(tx, &p.world, lo, hi).await?;
    let mut net = Network::load(tx, &p.world, p.seed as i64, pos).await?;
    let key = a.key.to_string();
    if matches!(kind, "farm.till" | "farm.ditch") {
        let ditch = kind == "farm.ditch";
        if net.plots.contains_key(&pos) {
            return Err(conflict("SITE_OCCUPIED", "此处已有田地、沟渠或施工"));
        }
        let overlays = world::overlays(tx, &p.world, lo, hi).await?;
        let at = |point: Point| overlays.iter().find(|o| (o.x, o.y) == point);
        let cell = world::cell(p.seed, pos.0, pos.1, at(pos));
        if cell.blocked
            || at(pos).is_some_and(|o| {
                o.working
                    || o.market.is_some()
                    || o.facility.is_some()
                    || o.entry
                    || o.dwelling.is_some()
                    || o.project.is_some()
            })
            || !(cell.tile == 0 || ditch && matches!(cell.tile, 1 | 2 | 6))
        {
            return Err(conflict(
                "UNSUITABLE_LAND",
                "请选空闲草地开田或空闲陆地挖渠",
            ));
        }
        if !ditch
            && !tx
                .query_one(
                    "SELECT deeds>(SELECT count(*) FROM farm_cells WHERE owner=$1 AND NOT ditch)
            FROM players WHERE id=$1",
                    &[&p.id],
                )
                .await
                .map_err(busy)?
                .get::<_, bool>(0)
        {
            return Err(conflict("NO_DEEDS", "可用田契不足"));
        }
        let source = neighbours(pos).into_iter().any(|(x, y)| {
            (0..crate::WORLD_SIZE).contains(&x)
                && (0..crate::WORLD_SIZE).contains(&y)
                && matches!(world::cell(p.seed, x, y, at((x, y))).tile, 3 | 4)
        });
        net.plots.insert(
            pos,
            Plot {
                owner: p.id.into(),
                source,
                ditch,
                wet: false,
                due: None,
                plant: None,
            },
        );
        let changes = net.changes(p.id, net.now).map_err(water_conflict)?;
        let duration = (if ditch { 60000 } else { 180000 })
            * (100 - super::food::bonus(tx, p.id, "pumpkin_soup", 15).await?)
            / 100;
        let row=tx.query_one("INSERT INTO farm_cells(world_id,x,y,owner,ditch,source,job,finish_at,duration_ms)
            VALUES($1,$2,$3,$4,$5,$6,$7,date_trunc('milliseconds',clock_timestamp())+$8::int*interval '1 millisecond',$8)
            RETURNING to_jsonb(finish_at)",&[&p.world,&pos.0,&pos.1,&p.id,&ditch,&source,&key,&duration]).await.map_err(busy)?;
        return Ok(
            json!({"work_id":key,"duration_ms":duration,"finish_at":row.get::<_,Value>(0),
            "water_changes":changes.len(),"expected_wet":changes.iter().any(|c|c.0==pos && c.1)}),
        );
    }
    let plot = net
        .plots
        .get(&pos)
        .filter(|p| p.due.is_none())
        .ok_or_else(|| conflict("NO_FIELD", "没有已完工的田地或沟渠"))?;
    if plot.owner != p.id {
        return Err(super::ApiError(
            axum::http::StatusCode::FORBIDDEN,
            "NO_PERMISSION",
            "只能操作自己的田地和沟渠".into(),
        ));
    }
    if matches!(kind, "farm.fill" | "farm.release") {
        if plot.ditch != (kind == "farm.fill") || plot.plant.is_some() {
            return Err(conflict("NOT_EMPTY", "只能清退空田或填回自己的沟渠"));
        }
        net.plots.remove(&pos);
        let changes = net.changes(p.id, net.now).map_err(water_conflict)?;
        let count = changes.len();
        tx.execute(
            "DELETE FROM farm_cells WHERE world_id=$1 AND x=$2 AND y=$3",
            &[&p.world, &pos.0, &pos.1],
        )
        .await
        .map_err(busy)?;
        net.apply(tx, changes, net.now).await?;
        return Ok(json!({"released":true,"water_changes":count}));
    }
    if plot.ditch {
        return Err(conflict("NO_FIELD", "沟渠不能种植"));
    }
    let (plant, result) = match kind {
        "farm.sow" => {
            if plot.plant.is_some() {
                return Err(conflict("NOT_EMPTY", "已有作物"));
            }
            let crop = target.crop.ok_or_else(|| invalid("需要种子编号"))?;
            let version = target.crop_version.ok_or_else(|| invalid("需要种子版本"))?;
            let plant = sow(tx, p.id, &key, crop, version, plot.wet, net.now).await?;
            let result = plant.describe(plot.wet);
            (Some(json!(plant)), result)
        }
        "farm.abandon" | "farm.harvest" => {
            let mut plant = plot
                .plant
                .clone()
                .ok_or_else(|| conflict("NO_CROP", "尚未播种"))?;
            plant.advance(p.seed as i64, plot.wet, net.now);
            let result = if kind == "farm.abandon" {
                json!({"abandoned":plant.crop})
            } else {
                harvest(tx, p.id, &key, &plant).await?
            };
            (None, result)
        }
        _ => return Err(invalid("未知田地操作")),
    };
    tx.execute(
        "UPDATE farm_cells SET plant=$4 WHERE world_id=$1 AND x=$2 AND y=$3",
        &[&p.world, &pos.0, &pos.1, &plant],
    )
    .await
    .map_err(busy)?;
    Ok(result)
}

async fn sow(
    tx: &Transaction<'_>,
    id: &str,
    key: &str,
    crop: i16,
    version: i64,
    wet: bool,
    now: i64,
) -> Result<Plant> {
    let price = tx
        .query_opt(
            "SELECT seed,seconds,shelf,wet,crop_version FROM prices WHERE id=$1 FOR SHARE",
            &[&crop],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| invalid("无效的种子编号"))?;
    if version != price.get::<_, i64>(4) {
        return Err(conflict("PRICE_CHANGED", "请重新查询种子价格"));
    }
    if wet != price.get::<_, bool>(3) {
        return Err(conflict("WATER_MISMATCH", "田地水况与种子不符"));
    }
    let cost = i64::from(price.get::<_, i32>(0));
    super::budget::charge(tx, id, cost).await?;
    let row = tx
        .query_opt(
            "UPDATE players SET balance=balance-$2 WHERE id=$1 AND balance>=$2
        RETURNING balance,gather_level(farming_xp*60000)",
            &[&id, &cost],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("INSUFFICIENT_FUNDS", "鲸币不足"))?;
    let balance: i64 = row.get(0);
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'购买种子')",
        &[&id, &key, &(-cost), &balance],
    )
    .await
    .map_err(busy)?;
    Ok(Plant {
        crop,
        version,
        needs_water: wet,
        grow_ms: i64::from(price.get::<_, i32>(1)) * 1000,
        shelf_seconds: price.get(2),
        level: row.get(1),
        last_ms: now,
        units: 0,
    })
}

async fn harvest(tx: &Transaction<'_>, id: &str, key: &str, plant: &Plant) -> Result<Value> {
    if !plant.ready() {
        return Err(conflict("NOT_READY", "作物尚未成熟"));
    }
    let item = format!("crop:{}", plant.crop);
    let batch = Uuid::new_v4().to_string();
    let row=tx.query_opt("WITH t AS (SELECT clock_timestamp() AS stamp)
        INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key)
        SELECT $1,$2,$3,1,t.stamp,t.stamp+$4::integer*interval '1 second',$5 FROM t
        WHERE (SELECT count(*) FROM inventory_batches WHERE owner=$2 AND (expires_at IS NULL OR expires_at>t.stamp))<frontier_inventory_limit($2)
        RETURNING to_jsonb(expires_at)",&[&batch,&id,&item,&plant.shelf_seconds,&key]).await.map_err(busy)?
        .ok_or_else(||conflict("BAG_FULL","背包已满，作物保留在田里"))?;
    tx.execute(
        "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,1)",
        &[&id, &key, &batch, &item],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "UPDATE players SET farming_xp=farming_xp+1 WHERE id=$1",
        &[&id],
    )
    .await
    .map_err(busy)?;
    Ok(
        json!({"batch":batch,"item":item,"quantity":1,"expires_at":row.get::<_,Value>(0),"farming_xp_delta":1}),
    )
}
