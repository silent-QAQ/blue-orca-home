use super::{
    Action, CENTER, Result, busy, conflict, invalid,
    work::{Actor, coord},
    world,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Site {
    cx: i32,
    cy: i32,
    permit_id: Option<uuid::Uuid>,
}

const HALF: i32 = 3;

fn near(cx: i32, cy: i32, x: i32, y: i32) -> bool {
    (x - x.clamp(cx - HALF, cx + HALF - 1)).abs() + (y - y.clamp(cy - HALF, cy + HALF - 1)).abs()
        <= 1
}

pub(super) async fn build(tx: &Transaction<'_>, p: &Actor<'_>, action: Action) -> Result<Value> {
    let site: Site = serde_json::from_value(action.args).map_err(|_| invalid("请提供住宅锚点"))?;
    let (cx, cy) = (coord(site.cx)?, coord(site.cy)?);
    if !near(cx, cy, p.x, p.y) {
        return Err(conflict("NOT_ADJACENT", "请到宅地附近建房"));
    }
    // First homes face south. Keep a walkable public approach beyond the door.
    let lo = (cx - HALF, cy - HALF);
    let hi = (cx + HALF - 1, cy + HALF - 1);
    let door = (cx, cy + HALF);
    let approach = (cx, door.1 + 1);
    if lo.0 < 0 || lo.1 < 0 || hi.0 >= crate::WORLD_SIZE || approach.1 >= crate::WORLD_SIZE {
        return Err(invalid("住宅或出口超出地图"));
    }
    let area_end = (hi.0, approach.1);
    world::lock_area(tx, &p.world, lo, area_end).await?;
    super::permits::authorize(
        tx,
        p,
        "build",
        super::permits::Plot {
            lo,
            hi,
            door_x: door.0,
        },
        site.permit_id,
    )
    .await?;
    let overlays = world::overlays(tx, &p.world, lo, area_end).await?;
    let existing=tx.query_one("SELECT EXISTS(SELECT FROM players WHERE world_id=$1 AND id<>$2 AND inside IS NULL
        AND x BETWEEN $3 AND $4 AND y BETWEEN $5 AND $6)
        OR EXISTS(SELECT FROM frontier_homes WHERE world_id=$1 AND door_x BETWEEN $3 AND $4 AND door_y+1 BETWEEN $5 AND $6)",
        &[&p.world,&p.id,&lo.0,&hi.0,&lo.1,&hi.1]).await.map_err(busy)?;
    if existing.get::<_, bool>(0) {
        return Err(conflict("SITE_OCCUPIED", "地块内有居民或其他住宅的通道"));
    }
    let footprint = (lo.1..=hi.1).flat_map(|y| (lo.0..=hi.0).map(move |x| (x, y)));
    for (x, y) in footprint.chain([door, approach]) {
        let o = overlays.iter().find(|o| o.x == x && o.y == y);
        let cell = world::cell(p.seed, x, y, o);
        if (x, y) != approach && world::protected(x, y) {
            return Err(conflict("PROTECTED", "住宅或出口进入传送塔保护区"));
        }
        if cell.blocked
            || o.is_some_and(|v| {
                v.dwelling.is_some()
                    || v.working
                    || v.farm.is_some()
                    || v.project.is_some()
                    || v.market.is_some()
                    || v.facility.is_some()
                    || v.entry
            })
            || ((x, y) != approach && !matches!(cell.tile, 0..=2 | 6))
        {
            return Err(conflict(
                "SITE_OCCUPIED",
                "地块或门口不可用，请避开道路、水域、房屋和未清理的资源",
            ));
        }
    }
    let operation = action.key.to_string();
    spend(tx, p.id, &operation, "wood", 40).await?;
    spend(tx, p.id, &operation, "stone", 20).await?;
    tx.execute(
        "INSERT INTO frontier_homes(owner,world_id,cx,cy,door_x,door_y) VALUES($1,$2,$3,$4,$3,$5)",
        &[&p.id, &p.world, &cx, &cy, &door.1],
    )
    .await
    .map_err(busy)?;
    tx.execute("INSERT INTO home_cells(owner,world_id,x,y,door)
        SELECT $1::text,$2::text,x,y,false FROM generate_series($3::int,$4::int) x,generate_series($5::int,$6::int) y
        UNION ALL SELECT $1,$2,$7,$8,true",
        &[&p.id,&p.world,&lo.0,&hi.0,&lo.1,&hi.1,&door.0,&door.1]).await.map_err(busy)?;
    tx.execute(
        "UPDATE players SET x=$2,y=$3,view_epoch=view_epoch+1,
        last_move=floor(extract(epoch FROM clock_timestamp())*1000)::bigint WHERE id=$1",
        &[&p.id, &door.0, &door.1],
    )
    .await
    .map_err(busy)?;
    Ok(
        json!({"level":1,"size":6,"interior_size":12,"cx":site.cx,"cy":site.cy,
        "door_x":door.0-CENTER,"door_y":door.1-CENTER,"spent":{"wood":40,"stone":20}}),
    )
}

pub(super) async fn spend(
    tx: &Transaction<'_>,
    id: &str,
    key: &str,
    item: &str,
    mut remaining: i32,
) -> Result<()> {
    let batches=tx.query("SELECT id,quantity FROM inventory_batches WHERE owner=$1 AND item=$2
        AND (expires_at IS NULL OR expires_at>clock_timestamp()) ORDER BY expires_at,created_at,id FOR UPDATE",
        &[&id,&item]).await.map_err(busy)?;
    for batch in batches {
        let b: String = batch.get(0);
        let quantity: i32 = batch.get(1);
        let used = quantity.min(remaining);
        if used == quantity {
            tx.execute("DELETE FROM inventory_batches WHERE id=$1", &[&b])
                .await
                .map_err(busy)?;
        } else {
            tx.execute(
                "UPDATE inventory_batches SET quantity=quantity-$2 WHERE id=$1",
                &[&b, &used],
            )
            .await
            .map_err(busy)?;
        }
        tx.execute(
            "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
            &[&id, &key, &b, &item, &(-used)],
        )
        .await
        .map_err(busy)?;
        remaining -= used;
        if remaining == 0 {
            return Ok(());
        }
    }
    Err(conflict(
        "MATERIALS_REQUIRED",
        &format!("材料不足：还缺 {remaining} 份{item}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn building_reach_excludes_diagonal_and_distant_cells() {
        assert!(near(30, 30, 27, 27));
        assert!(near(30, 30, 32, 33));
        assert!(!near(30, 30, 33, 33));
        assert!(!near(30, 30, 30, 34));
    }
}
