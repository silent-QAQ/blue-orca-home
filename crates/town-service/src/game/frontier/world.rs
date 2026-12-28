use super::{Action, ApiError, CENTER, Game, Reply, Result, TOWERS, busy, conflict, invalid};
use crate::{CHUNK_SIZE, WORLD_SIZE};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use deadpool_postgres::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn destinations() -> Value {
    json!(
        TOWERS.map(|(id, name, x, y)| json!({"id":id,"name":name,"x":x,"y":y,
        "resources":["wood","stone","fish"]}))
    )
}

pub(super) fn tower(x: i32, y: i32) -> Option<&'static str> {
    TOWERS
        .iter()
        .find(|(_, _, tx, ty)| {
            (-15..15).contains(&(x - CENTER - tx)) && (-15..15).contains(&(y - CENTER - ty))
        })
        .map(|t| t.0)
}

pub(super) fn protected(x: i32, y: i32) -> bool {
    TOWERS
        .iter()
        .any(|(_, _, tx, ty)| (x - CENTER - tx).pow(2) + (y - CENTER - ty).pow(2) <= 120 * 120)
}

#[derive(Serialize, PartialEq, Eq, Debug, Copy, Clone)]
pub(super) struct Window {
    min_cx: i32,
    min_cy: i32,
    max_cx: i32,
    max_cy: i32,
}

impl Window {
    pub(super) fn at(x: i32, y: i32) -> Self {
        let start = |u: i32| {
            ((u + CHUNK_SIZE / 2) / CHUNK_SIZE - 2)
                .clamp(0, crate::div_ceil(WORLD_SIZE, CHUNK_SIZE) - 4)
        };
        let (min_cx, min_cy) = (start(x), start(y));
        Self {
            min_cx,
            min_cy,
            max_cx: min_cx + 3,
            max_cy: min_cy + 3,
        }
    }

    pub(super) fn contains(&self, cx: i32, cy: i32) -> bool {
        (self.min_cx..=self.max_cx).contains(&cx) && (self.min_cy..=self.max_cy).contains(&cy)
    }
}

pub(super) fn weather(seed: i64, period: i32) -> &'static str {
    match (crate::hash01(seed as u64 ^ 0x57454154, period, 0) * 100.) as u8 {
        0..=44 => "sunny",
        45..=74 => "rain",
        75..=89 => "fog",
        _ => "starlight",
    }
}

pub(super) fn describe(data: &mut Value, x: i32, y: i32, seed: i64, period: i32) {
    data["window"] = json!(Window::at(x, y));
    data["location"]["tower_id"] = json!(tower(x, y));
    data["location"]["protected"] = json!(protected(x, y));
    data["weather"] = json!({"current":weather(seed,period),"next":weather(seed,period+1),
        "changes_at":data["weather_changes_at"].take()});
    if let Some(map) = data.as_object_mut() {
        map.remove("weather_changes_at");
    }
}

// All sampling uses global internal coordinates. The four approaches run past
// the protection boundary onto the existing road grid even if the base is sea.
fn ground(seed: u64, x: i32, y: i32) -> (u8, Option<u8>) {
    for (_, _, tx, ty) in TOWERS {
        let (dx, dy) = (x - CENTER - tx, y - CENTER - ty);
        if dx.abs() > 132 || dy.abs() > 132 {
            continue;
        }
        if ((-15..15).contains(&dx) && (-15..15).contains(&dy)) || dx.abs() <= 1 || dy.abs() <= 1 {
            return (5, None);
        }
        // Small clearings next to the eastern approach. Keep the grid roads
        // clear; each tree/rock is reachable from the adjacent path.
        if (24..=98).contains(&dx) && dy.abs() == 2 && x % 240 >= 3 {
            if dy == 2 && dx % 3 == 0 {
                return (6, Some((crate::hash01(seed, x, y) * 10.) as u8));
            }
            if dy == -2 && dx % 6 == 0 {
                return (2, Some(25 + (crate::hash01(seed, x, y) * 7.) as u8));
            }
        }
        if (-32..=-25).contains(&dx) && (2..=6).contains(&dy) && x % 240 >= 3 {
            return (3, None);
        }
        if dx.abs() == 2 || dy.abs() == 2 {
            return (0, None);
        }
    }
    let tile = crate::tile_at(seed, x, y);
    (tile, crate::decoration_at(seed, x, y, tile))
}

pub(super) fn natural_water(seed: u64, x: i32, y: i32) -> bool {
    matches!(ground(seed, x, y).0, 3 | 4)
}

fn passable((tile, object): (u8, Option<u8>)) -> bool {
    !matches!(tile, 3 | 4) && !matches!(object, Some(0..=9 | 25..=31))
}

#[derive(Deserialize)]
pub(super) struct Overlay {
    pub x: i32,
    pub y: i32,
    pub tile: Option<i16>,
    pub generation: i64,
    depleted: bool,
    pub working: bool,
    pub dwelling: Option<String>,
    rgba: Option<u32>,
    pub farm: Option<Value>,
    door: Option<bool>,
    pub project: Option<String>,
    pub passage: bool,
    pub market: Option<String>,
    pub facility: Option<Value>,
    pub entry: bool,
}

pub(super) struct Cell {
    pub tile: u8,
    pub object: Option<u8>,
    pub blocked: bool,
}

pub(super) fn cell(seed: u64, x: i32, y: i32, overlay: Option<&Overlay>) -> Cell {
    let base = ground(seed, x, y);
    let tile = overlay.and_then(|o| o.tile).map_or(base.0, |t| t as u8);
    let object = base.1.filter(|_| {
        !overlay.is_some_and(|o| {
            o.tile.is_some()
                || o.depleted
                || o.entry
                || o.market.is_some()
                || o.facility.is_some()
                || o.dwelling.is_some()
                || o.farm.is_some()
        })
    });
    Cell {
        tile,
        object,
        blocked: !passable((tile, object))
            || overlay.is_some_and(|o| o.door == Some(false) && !o.passage),
    }
}

pub(super) async fn overlays(
    tx: &Transaction<'_>,
    world: &str,
    lo: (i32, i32),
    hi: (i32, i32),
) -> Result<Vec<Overlay>> {
    tx.query(
        "SELECT to_jsonb(c) FROM travel_land($1,$2,$3,$4,$5) c",
        &[&world, &lo.0, &lo.1, &hi.0, &hi.1],
    )
    .await
    .map_err(busy)?
    .into_iter()
    .map(|r| serde_json::from_value(r.get(0)).map_err(|e| busy(e).into()))
    .collect()
}

// Transactions only touch the actor's locked row and the affected spatial
// partitions. Take the latter in a stable order, including across chunk edges.
pub(super) async fn lock_area(
    tx: &Transaction<'_>,
    world: &str,
    lo: (i32, i32),
    hi: (i32, i32),
) -> Result<()> {
    for cy in lo.1 / CHUNK_SIZE..=hi.1 / CHUNK_SIZE {
        for cx in lo.0 / CHUNK_SIZE..=hi.0 / CHUNK_SIZE {
            tx.query_one(
                "SELECT pg_advisory_xact_lock(hashtext($1),$2)",
                &[&world, &(cy * 100 + cx)],
            )
            .await
            .map_err(busy)?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct View {
    view_epoch: i64,
}

fn outside() -> ApiError {
    ApiError(
        StatusCode::FORBIDDEN,
        "OUT_OF_VIEW",
        "区块不在当前视野内".into(),
    )
}

pub(super) async fn chunk(
    State(g): State<Game>,
    h: HeaderMap,
    Path((world, cx, cy)): Path<(String, i32, i32)>,
    Query(view): Query<View>,
) -> Reply {
    let p = g.player(&h).await?;
    let epoch = view.view_epoch;
    let row=g.pool.get().await.map_err(busy)?.query_opt(
        "SELECT p.x,p.y,w.seed FROM players p JOIN worlds w ON w.id=p.world_id
         WHERE p.id=$1 AND p.world_id=$2 AND p.view_epoch=$3 AND NOT p.suspended AND p.inside IS NULL",
        &[&p.id,&world,&epoch]).await.map_err(busy)?.ok_or_else(outside)?;
    let window = Window::at(row.get(0), row.get(1));
    if !window.contains(cx, cy) {
        return Err(outside());
    }
    let seed = row.get::<_, i64>(2) as u64;
    let permit = g.workers.clone().try_acquire_owned().map_err(busy)?;
    let (x0, y0) = (cx * CHUNK_SIZE, cy * CHUNK_SIZE);
    let (width, height) = (
        (WORLD_SIZE - x0).min(CHUNK_SIZE),
        (WORLD_SIZE - y0).min(CHUNK_SIZE),
    );
    let cells = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        (y0..y0 + height)
            .flat_map(|y| (x0..x0 + width).map(move |x| ground(seed, x, y)))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(busy)?;
    // A teleport during generation invalidates this response. Check again and
    // project only the actors and overrides inside this one authorized block.
    let row=g.pool.get().await.map_err(busy)?.query_opt(
        "WITH land AS MATERIALIZED (
             SELECT * FROM travel_land($2,$4,$6,$5,$7)
         ), facades AS (
             SELECT h.owner, h.cx-h.level-2+shift.dx-r.origin_x AS x0,
                    h.cy-h.level-2+shift.dy-r.origin_y AS y0, r.cells
             FROM (SELECT DISTINCT dwelling FROM land WHERE dwelling IS NOT NULL) visible
             JOIN frontier_homes h ON h.owner=visible.dwelling AND h.world_id=$2
             CROSS JOIN LATERAL (
                 SELECT origin_x,origin_y,cells FROM home_canvas_revisions
                 WHERE owner=h.owner AND layer='exterior' ORDER BY sequence DESC LIMIT 1
             ) r
             CROSS JOIN LATERAL (
                 SELECT coalesce(sum(expand_left),0)::int AS dx,coalesce(sum(expand_up),0)::int AS dy
                 FROM home_projects WHERE owner=h.owner AND completed_ms IS NOT NULL
             ) shift
         ), artwork AS (
             SELECT f.owner,f.x0+c.x AS x,f.y0+c.y AS y,c.rgba
             FROM facades f CROSS JOIN LATERAL jsonb_to_recordset(f.cells) c(x int,y int,rgba bigint)
         )
         SELECT (SELECT jsonb_agg(jsonb_build_object('id',a.id,'name',a.display_name,
             'x',a.x-$8,'y',a.y-$8,'appearance_version',coalesce(rp.appearance_version,0),
             'appearance',rp.appearance)) FROM players a LEFT JOIN resident_profiles rp ON rp.id=a.id WHERE a.world_id=p.world_id AND a.id<>p.id
             AND NOT a.suspended AND a.inside IS NULL AND a.last_seen>now()-interval '30 seconds'
             AND a.x BETWEEN $4 AND $5 AND a.y BETWEEN $6 AND $7
             AND NOT EXISTS (SELECT FROM relations r WHERE status='blocked'
                 AND ((r.player=p.id AND r.other=a.id) OR (r.player=a.id AND r.other=p.id)))) ,
         (SELECT coalesce(jsonb_agg(to_jsonb(c)||jsonb_build_object('rgba',a.rgba)),'[]'::jsonb)
          FROM land c LEFT JOIN artwork a ON a.owner=c.dwelling AND a.x=c.x AND a.y=c.y)
         FROM players p WHERE p.id=$1 AND p.world_id=$2 AND p.view_epoch=$3 AND NOT p.suspended AND p.inside IS NULL",
        &[&p.id,&world,&epoch,&x0,&(x0+width-1),&y0,&(y0+height-1),&CENTER])
        .await.map_err(busy)?.ok_or_else(outside)?;
    let residents = row.get::<_, Option<Value>>(0).unwrap_or_else(|| json!([]));
    let mut cells = cells;
    let overrides: Vec<Overlay> = serde_json::from_value(row.get(1)).map_err(busy)?;
    let mut homes = Vec::new();
    let mut markets = Vec::new();
    let mut facilities = Vec::new();
    let mut village_entries = Vec::new();
    let mut farms = Vec::new();
    let mut nodes = std::collections::HashMap::new();
    for o in &overrides {
        let index = ((o.y - y0) * width + o.x - x0) as usize;
        let c = cell(seed, o.x, o.y, Some(o));
        cells[index] = (c.tile, c.object);
        if o.entry {
            village_entries.push([o.x - CENTER, o.y - CENTER]);
        }
        if let Some(info) = &o.facility {
            facilities.push(json!({"x":o.x-CENTER,"y":o.y-CENTER,"facility":info}));
        }
        if let Some(venue) = &o.market {
            markets.push(json!({"x":o.x-CENTER,"y":o.y-CENTER,"venue_id":venue}));
        }
        if let Some(owner) = &o.dwelling {
            homes.push(
                json!({"x":o.x-CENTER,"y":o.y-CENTER,"owner":owner,"door":o.door,
                "project_id":o.project,"passage":o.passage,"rgba":o.rgba}),
            );
        }
        if let Some(mut farm) = o.farm.clone() {
            farm["x"] = json!(o.x - CENTER);
            farm["y"] = json!(o.y - CENTER);
            farms.push(farm);
        }
        nodes.insert(index, (o.generation, o.working));
    }
    let mut tiles = Vec::with_capacity(cells.len());
    let mut decorations = Vec::new();
    for (i, (tile, kind)) in cells.into_iter().enumerate() {
        tiles.push(tile);
        if let Some(kind) = kind {
            let (x, y) = (x0 + i as i32 % width, y0 + i as i32 / width);
            let (generation, working) = nodes.get(&i).copied().unwrap_or((1, false));
            decorations.push(json!({"x":x-CENTER,"y":y-CENTER,"kind":kind,
                "item":super::work::resource(seed,x,y,kind),"generation":generation,"working":working}));
        }
    }
    Ok(Json(
        json!({"world_id":world,"view_epoch":epoch,"chunk_x":cx,"chunk_y":cy,
        "origin_x":x0-CENTER,"origin_y":y0-CENTER,"width":width,"height":height,
        "tiles":tiles,"decorations":decorations,"residents":residents,"home_cells":homes,"farm_cells":farms,"market_cells":markets,"facility_cells":facilities,"village_entries":village_entries}),
    ))
}

#[derive(Deserialize)]
pub(super) struct TravelPage {
    after: Option<String>,
}

pub(super) async fn travel(
    State(g): State<Game>,
    h: HeaderMap,
    Query(page): Query<TravelPage>,
) -> Reply {
    let after = page.after.unwrap_or_default();
    if after.len() > 128 {
        return Err(invalid("村庄游标过长"));
    }
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    super::work::finish(&tx, &p.id).await?;
    let r = tx
        .query_opt(include_str!("state.sql"), &[&p.id, &CENTER])
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    let s: Value = r.get(0);
    let origin = tower(r.get(1), r.get(2));
    let board = if let (Some(_), Some(w)) = (origin, s["location"]["world_id"].as_str()) {
        super::village_travel::directory(&tx, &p.id, w, &after).await?
    } else {
        json!({"villages":[],"next_after":null})
    };
    tx.commit().await.map_err(busy)?;
    Ok(Json(
        json!({"server_time":s["server_time"],"world_id":s["location"]["world_id"],
        "current_tower":origin,"revision":s["revision"],"villages":board["villages"],"next_after":board["next_after"],
        "towers":destinations(),"home":s["home"],"residence":s["residence"],"cooldowns":s["cooldowns"]}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    dx: i32,
    dy: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Teleport {
    mode: String,
    target_id: Option<String>,
}

pub(super) async fn apply(tx: &Transaction<'_>, id: &str, action: Action) -> Result<Value> {
    let row = tx
        .query_opt(
            "SELECT p.world_id,p.x,p.y,p.last_move,p.revision,w.seed,
         floor(extract(epoch FROM clock_timestamp())*1000)::bigint,
         p.tower_ready_at IS NULL OR p.tower_ready_at<=clock_timestamp(),
         p.home_ready_at IS NULL OR p.home_ready_at<=clock_timestamp(),
         (SELECT item FROM frontier_vehicle_state WHERE owner=p.id),
         (SELECT count(*) FROM inventory_batches WHERE owner=p.id
            AND (expires_at IS NULL OR expires_at>clock_timestamp()))
         FROM players p JOIN worlds w ON p.world_id=w.id
         WHERE p.id=$1 AND p.inside IS NULL",
            &[&id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    let world: String = row.get(0);
    let (x, y) = (row.get::<_, i32>(1), row.get::<_, i32>(2));
    if action.expected_version != row.get::<_, i64>(4) {
        return Err(conflict("VERSION_CONFLICT", "位置已改变，请重新观察"));
    }
    let now: i64 = row.get(6);
    let vehicle: Option<String> = row.get(9);
    let ferry = vehicle.as_deref() == Some("rune_ferry");
    let teleport = action.kind == "move.teleport";
    if teleport && vehicle.as_deref() == Some("levitating_cart") && row.get::<_, i64>(10) > 100 {
        return Err(conflict(
            "VEHICLE_OVERLOADED",
            "货车载量超过普通背包上限，请先卸货再传送",
        ));
    }
    let mut residence = None;
    let mut departure_settled = false;
    let (nx, ny, charge, returning) = if teleport {
        let t: Teleport =
            serde_json::from_value(action.args).map_err(|_| invalid("传送参数无效"))?;
        if t.mode == "home" {
            if t.target_id.is_some() {
                return Err(invalid("回家无需指定目标"));
            }
            let home = tx
                .query_opt(
                    "SELECT door_x,door_y,owner FROM frontier_homes
                     WHERE owner=frontier_residence($1,rental_ms()) AND world_id=$2",
                    &[&id, &world],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| conflict("NO_HOME", "尚未绑定住所"))?;
            let door = (home.get::<_, i32>(0), home.get::<_, i32>(1));
            residence = Some(home.get::<_, String>(2));
            if door == (x, y) {
                return Err(invalid("已在家门外"));
            }
            if !row.get::<_, bool>(8) {
                return Err(ApiError(
                    StatusCode::TOO_MANY_REQUESTS,
                    "COOLDOWN",
                    "回家冷却尚未结束".into(),
                ));
            }
            (door.0, door.1, false, true)
        } else if t.mode == "village" {
            if tower(x, y).is_none() {
                return Err(conflict("NOT_AT_TOWER", "须从传送塔内前往村庄"));
            }
            let id_to = t
                .target_id
                .as_deref()
                .filter(|id| !id.is_empty() && id.len() <= 128)
                .ok_or_else(|| invalid("请指定村庄编号"))?;
            super::work::cancel(tx, id).await?;
            departure_settled = true;
            let (nx, ny) =
                super::village_travel::target(tx, id, &world, id_to, row.get::<_, i64>(5) as u64)
                    .await?;
            (nx, ny, false, false)
        } else if t.mode == "tower" {
            let target = TOWERS
                .iter()
                .find(|twr| Some(twr.0) == t.target_id.as_deref())
                .ok_or_else(|| invalid("传送塔不存在"))?;
            let origin = tower(x, y);
            if origin == Some(target.0) {
                return Err(invalid("已在目标塔内"));
            }
            if origin.is_none() && !row.get::<_, bool>(7) {
                return Err(ApiError(
                    StatusCode::TOO_MANY_REQUESTS,
                    "COOLDOWN",
                    "赴塔冷却尚未结束".into(),
                ));
            }
            (
                target.2 + CENTER,
                target.3 + CENTER,
                origin.is_none(),
                false,
            )
        } else {
            return Err(invalid("传送方式无效"));
        }
    } else {
        let s: Step = serde_json::from_value(action.args).map_err(|_| invalid("步行参数无效"))?;
        let (nx, ny) = crate::game::check_step((x, y), (s.dx, s.dy), row.get(3), now).map_err(
            |(status, Json(body))| {
                if status == StatusCode::TOO_MANY_REQUESTS {
                    ApiError(status, "COOLDOWN", body.message)
                } else {
                    invalid(&body.message)
                }
            },
        )?;
        (nx, ny, false, false)
    };
    // Settle departure before taking the destination area lock. An invalid
    // destination rolls back the entire transaction, including departure.
    if !departure_settled
        && (teleport
            || (!super::construction::stays_on_site(tx, id, nx, ny).await?
                && !super::public_works::stays_on_site(tx, id, nx, ny).await?))
    {
        super::work::cancel(tx, id).await?;
    }
    lock_area(tx, &world, (nx, ny), (nx, ny)).await?;
    let area = overlays(tx, &world, (nx, ny), (nx, ny)).await?;
    let destination = cell(row.get::<_, i64>(5) as u64, nx, ny, area.first());
    let can_enter_water = ferry
        && natural_water(row.get::<_, i64>(5) as u64, nx, ny)
        && destination.object.is_none()
        && area.first().is_none_or(|o| {
            o.tile.is_none()
                && !o.entry
                && o.dwelling.is_none()
                && o.farm.is_none()
                && o.market.is_none()
                && o.facility.is_none()
        });
    if (destination.blocked && !can_enter_water)
        || (returning
            && !area
                .first()
                .is_some_and(|o| o.door == Some(true) && o.dwelling == residence))
    {
        return Err(conflict("BLOCKED", "目标格不可通行"));
    }
    if teleport && ferry && natural_water(row.get::<_, i64>(5) as u64, x, y) {
        let batch = Uuid::new_v4().to_string();
        if tx
            .execute(
                "INSERT INTO inventory_batches(id,owner,item,quantity,source_key)
             SELECT $1,$2,'rune_ferry',1,$3 WHERE
               (SELECT count(*) FROM inventory_batches WHERE owner=$2
                 AND (expires_at IS NULL OR expires_at>statement_timestamp()))
                 < frontier_inventory_limit($2)",
                &[&batch, &id, &action.key.to_string()],
            )
            .await
            .map_err(busy)?
            != 1
        {
            return Err(conflict("INVENTORY_FULL", "背包已满，无法传送收回渡舟"));
        }
        tx.execute(
            "DELETE FROM frontier_vehicle_state WHERE owner=$1 AND item='rune_ferry'",
            &[&id],
        )
        .await
        .map_err(busy)?;
        tx.execute(
            "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,'rune_ferry',1)",
            &[&id,&action.key.to_string(),&batch],
        ).await.map_err(busy)?;
    }
    let renew = teleport || Window::at(x, y) != Window::at(nx, ny);
    let after=tx.query_one(
        "UPDATE players SET x=$2,y=$3,last_move=$4,last_seen=clock_timestamp(),revision=revision+1,
            view_epoch=view_epoch+CASE WHEN $5 THEN 1 ELSE 0 END,
            tower_ready_at=CASE WHEN $6 THEN date_trunc('milliseconds',clock_timestamp())+interval '2 hours'
                ELSE tower_ready_at END,
            home_ready_at=CASE WHEN $7 THEN date_trunc('milliseconds',clock_timestamp())+interval '2 hours'
                ELSE home_ready_at END
         WHERE id=$1 RETURNING revision,view_epoch,
            to_char(tower_ready_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'),
            to_char(home_ready_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
        &[&id,&nx,&ny,&now,&renew,&charge,&returning]).await.map_err(busy)?;
    Ok(
        json!({"x":nx-CENTER,"y":ny-CENTER,"tower_id":tower(nx,ny),"protected":protected(nx,ny),
        "window":Window::at(nx,ny),"revision":after.get::<_,i64>(0),"view_epoch":after.get::<_,i64>(1),
        "tower_ready_at":after.get::<_,Option<String>>(2),"home_ready_at":after.get::<_,Option<String>>(3)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_positions_have_exactly_four_readable_blocks_per_axis() {
        for u in 0..WORLD_SIZE {
            let w = Window::at(u, u);
            assert!(w.contains(u / 120, u / 120));
            assert!(w.min_cx >= 0 && w.max_cx <= 83 && w.max_cx - w.min_cx == 3);
        }
        assert_eq!(Window::at(4979, 0).min_cx, 39);
        assert_eq!(Window::at(4980, 0).min_cx, 40);
        assert_eq!(Window::at(9999, 9999).min_cy, 80);
    }

    #[test]
    fn tower_access_is_square_and_protection_is_circular() {
        for (name, _, x, y) in TOWERS {
            let (x, y) = (x + CENTER, y + CENTER);
            assert_eq!(tower(x - 15, y + 14), Some(name));
            assert_eq!(tower(x - 16, y), None);
            assert_eq!(tower(x, y + 15), None);
            assert!(protected(x + 120, y));
            assert!(!protected(x + 120, y + 1));
            assert!(!protected(x + 121, y));
            for i in -121..=121 {
                assert!(passable(ground(42, x + i, y)) && passable(ground(42, x, y + i)));
            }
            let count = |dy, range: std::ops::RangeInclusive<u8>| {
                (16..120)
                    .filter(|dx| {
                        ground(42, x + dx, y + dy)
                            .1
                            .is_some_and(|k| range.contains(&k))
                    })
                    .count()
            };
            assert!(count(2, 0..=9) >= 20 && count(-2, 25..=31) >= 10);
            assert_eq!(ground(42, x - 26, y + 2).0, 3);
        }
    }
}
