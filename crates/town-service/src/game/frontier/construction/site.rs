use super::*;
fn one() -> i32 {
    1
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::game::frontier) struct Shape {
    #[serde(default = "one")]
    expand_left: i32,
    #[serde(default = "one")]
    expand_up: i32,
    permit_id: Option<Uuid>,
}
struct Plan {
    cx: i32,
    cy: i32,
    level: i32,
    door: i32,
    plot: super::super::permits::Plot,
    added: i32,
    details: Value,
}

pub(super) fn near(p: &Actor<'_>, cx: i32, cy: i32, level: i32) -> bool {
    let h = level + 2;
    p.x.abs_diff(p.x.clamp(cx - h, cx + h - 1)) + p.y.abs_diff(p.y.clamp(cy - h, cy + h - 1)) <= 1
}
async fn plan(tx: &Transaction<'_>, p: &Actor<'_>, s: &Shape) -> Result<Plan> {
    if !(0..=2).contains(&s.expand_left) || !(0..=2).contains(&s.expand_up) {
        return Err(invalid("扩展方向各为 0 至 2 格"));
    }
    let r=tx.query_opt("SELECT cx,cy,level,door_x,door_y,EXISTS(SELECT FROM home_projects WHERE owner=$1 AND completed_ms IS NULL) FROM frontier_homes WHERE owner=$1 AND world_id=$2",&[&p.id,&p.world]).await.map_err(busy)?.ok_or_else(||conflict("NO_HOME","尚未建房"))?;
    if r.get(5) {
        return Err(conflict("PROJECT_ACTIVE", "扩建正在进行"));
    }
    let (x, y, old, door, old_y): (i32, i32, i32, i32, i32) =
        (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4));
    if old >= 16 {
        return Err(conflict("MAX_LEVEL", "家园已满级"));
    }
    let level = old + 1;
    let h = level + 2;
    let cx = x + 1 - s.expand_left;
    let cy = y + 1 - s.expand_up;
    if !near(p, cx, cy, level) {
        return Err(conflict("NOT_AT_SITE", "请到宅地附近"));
    }
    let lo = (cx - h, cy - h);
    let hi = (cx + h - 1, cy + h - 1);
    let end = (hi.0, hi.1 + 2);
    if lo.0 < 0 || lo.1 < 0 || end.0 >= crate::WORLD_SIZE || end.1 >= crate::WORLD_SIZE {
        return Err(invalid("扩建或出口超出世界"));
    }
    world::lock_area(tx, &p.world, lo, end).await?;
    let overlays = world::overlays(tx, &p.world, lo, end).await?;
    let mut conflicts = vec![];
    let mut added_cells = vec![];
    let points = (lo.1..=hi.1).flat_map(|b| (lo.0..=hi.0).map(move |a| (a, b)));
    for (a, b) in points.chain([(door, hi.1 + 1), (door, end.1)]) {
        if (x - old - 2..x + old + 2).contains(&a) && (y - old - 2..y + old + 2).contains(&b) {
            continue;
        }
        if b <= hi.1 {
            added_cells.push([a - CENTER, b - CENTER]);
        }
        let o = overlays.iter().find(|o| o.x == a && o.y == b);
        let c = world::cell(p.seed, a, b, o);
        if c.blocked
            || o.is_some_and(|o| {
                o.working
                    || o.market.is_some()
                    || o.facility.is_some()
                    || o.entry
                    || o.farm.is_some()
                    || o.dwelling.as_deref().is_some_and(|v| v != p.id)
            })
            || (b != end.1 && (world::protected(a, b) || !matches!(c.tile, 0..=2 | 6)))
        {
            conflicts.push([a - CENTER, b - CENTER]);
        }
    }
    let occupied=tx.query("SELECT x,y FROM players WHERE world_id=$1 AND inside IS NULL AND x BETWEEN $2 AND $3 AND y BETWEEN $4 AND $5 AND NOT (x=$6 AND y>=$7)
        UNION SELECT door_x,door_y+1 FROM frontier_homes WHERE world_id=$1 AND owner<>$8 AND door_x BETWEEN $2 AND $3 AND door_y+1 BETWEEN $4 AND $5",&[&p.world,&lo.0,&hi.0,&lo.1,&hi.1,&door,&old_y,&p.id]).await.map_err(busy)?;
    for r in occupied {
        conflicts.push([r.get::<_, i32>(0) - CENTER, r.get::<_, i32>(1) - CENTER]);
    }
    let added = added_cells.len() as i32;
    let details = json!({"cx":cx-CENTER,"cy":cy-CENTER,"level":level,"size":2*h,"interior_size":4*h,"added_cells":added,"cells":added_cells,"door_x":door-CENTER,"door_y":cy+h-CENTER,"conflicts":conflicts,"feasible":conflicts.is_empty(),"cost":{"wood":added,"stone":added/2,"coins":added*2},"base_hours":added,"expand_left":s.expand_left,"expand_up":s.expand_up});
    Ok(Plan {
        cx,
        cy,
        level,
        door,
        plot: super::super::permits::Plot {
            lo,
            hi,
            door_x: door,
        },
        added,
        details,
    })
}

pub(in crate::game::frontier) async fn preview(
    State(g): State<Game>,
    h: HeaderMap,
    Query(s): Query<Shape>,
) -> Reply {
    let u = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::super::lock_profile(&tx, &u.id).await?;
    let r=tx.query_opt("SELECT world_id,x,y,seed,revision,to_jsonb(clock_timestamp()) FROM players p JOIN worlds w ON p.world_id=w.id WHERE p.id=$1 AND inside IS NULL",&[&u.id]).await.map_err(busy)?.ok_or_else(||conflict("NOT_JOINED","请先进入世界"))?;
    let actor = Actor {
        id: &u.id,
        world: r.get(0),
        x: r.get(1),
        y: r.get(2),
        seed: r.get::<_, i64>(3) as u64,
    };
    let plan = plan(&tx, &actor, &s).await?;
    let village = super::super::permits::jurisdiction(&tx, &actor.world, plan.plot).await?;
    let mut result = plan.details;
    result["permit_required"] = json!(village.is_some());
    result["permit_village"] = json!(village);
    result["revision"] = json!(r.get::<_, i64>(4));
    result["server_time"] = r.get(5);
    Ok(Json(result))
}

pub(in crate::game::frontier) async fn expand(
    tx: &Transaction<'_>,
    p: &Actor<'_>,
    a: Action,
) -> Result<Value> {
    let s: Shape = serde_json::from_value(a.args).map_err(|_| invalid("扩建参数无效"))?;
    let Plan {
        cx,
        cy,
        level,
        door,
        plot,
        added,
        mut details,
    } = plan(tx, p, &s).await?;
    super::super::permits::authorize(tx, p, "expand", plot, s.permit_id).await?;
    if details["feasible"] != true {
        return Err(conflict("SITE_OCCUPIED", "新增宅地或出口不可用"));
    }
    let key = a.key.to_string();
    let id = Uuid::new_v4().to_string();
    let cost = i64::from(added) * 2;
    super::super::budget::charge(tx, p.id, cost).await?;
    home::spend(tx, p.id, &key, "wood", added).await?;
    home::spend(tx, p.id, &key, "stone", added / 2).await?;
    let row = tx
        .query_opt(
            "UPDATE players SET balance=balance-$2 WHERE id=$1 AND balance>=$2 RETURNING balance",
            &[&p.id, &cost],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("INSUFFICIENT_FUNDS", "鲸币不足"))?;
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'家园扩建')",
        &[&p.id, &key, &(-cost), &row.get::<_, i64>(0)],
    )
    .await
    .map_err(busy)?;
    let now = clock(tx).await?;
    let due = now + i64::from(added) * HOUR;
    let h = level + 2;
    tx.execute("INSERT INTO home_projects(id,owner,level,cx,cy,door_x,door_y,expand_left,expand_up,started_ms,updated_ms,due_ms,remaining) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$10,$11,$12)",&[&id,&p.id,&level,&cx,&cy,&door,&(cy+h),&s.expand_left,&s.expand_up,&now,&due,&((due-now)*100)]).await.map_err(busy)?;
    // Leave the old door intact and keep the path south through the reserved strip walkable.
    tx.execute("INSERT INTO home_cells(owner,world_id,x,y,door,project,passage)
        SELECT f.owner,f.world_id,a,b,false,$2,a=f.door_x AND b>=f.door_y FROM frontier_homes f,
        generate_series($3::int,$4::int) a,generate_series($5::int,$6::int) b
        WHERE f.owner=$1 AND (b<=$7 OR a=f.door_x) AND NOT EXISTS(SELECT FROM home_cells c WHERE c.owner=f.owner AND c.x=a AND c.y=b)",
        &[&p.id,&id,&(cx-h),&(cx+h-1),&(cy-h),&(cy+h+1),&(cy+h-1)]).await.map_err(busy)?;
    details["project_id"] = json!(id);
    details["finish_at_ms"] = json!(due);
    details["spent"] = details["cost"].clone();
    Ok(details)
}
pub(super) async fn complete(tx: &Transaction<'_>, id: &str, owner: &str, at: i64) -> Result<()> {
    let r=tx.query_one("SELECT f.world_id,j.door_x,f.door_y,j.door_y,j.cx,j.cy,j.level+2 FROM home_projects j JOIN frontier_homes f USING(owner) WHERE j.id=$1",&[&id]).await.map_err(busy)?;
    let (w, x, old, y): (&str, i32, i32, i32) = (r.get(0), r.get(1), r.get(2), r.get(3));
    let (cx, cy, half): (i32, i32, i32) = (r.get(4), r.get(5), r.get(6));
    world::lock_area(tx, w, (cx - half, cy - half), (cx + half - 1, y + 1)).await?;
    let actors=tx.query("SELECT id FROM players WHERE id=$1 OR id IN(SELECT worker FROM home_helpers WHERE project=$2 AND left_ms IS NULL) OR (world_id=$3 AND inside IS NULL AND x=$4 AND y>=$5 AND y<$6) ORDER BY id",&[&owner,&id,&w,&x,&old,&y]).await.map_err(busy)?;
    for actor in actors {
        let who: &str = actor.get(0);
        if tx
            .query_opt(
                "SELECT id FROM players WHERE id=$1 FOR UPDATE SKIP LOCKED",
                &[&who],
            )
            .await
            .map_err(busy)?
            .is_none()
        {
            return Err(conflict("PROJECT_BUSY", "正在切换入口，请刷新"));
        }
        tx.execute(
            "UPDATE players SET revision=revision+1 WHERE id=$1",
            &[&who],
        )
        .await
        .map_err(busy)?;
    }
    tx.execute("UPDATE players SET y=$5,view_epoch=view_epoch+1 WHERE world_id=$1 AND inside IS NULL AND x=$2 AND y>=$3 AND y<$4",&[&w,&x,&old,&y,&y]).await.map_err(busy)?;
    tx.execute(
        "UPDATE home_helpers SET left_ms=$2 WHERE project=$1 AND left_ms IS NULL",
        &[&id, &at],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "DELETE FROM home_cells WHERE project=$1 AND y>$2",
        &[&id, &y],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "UPDATE home_cells SET door=false WHERE owner=$1 AND door",
        &[&owner],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "UPDATE home_cells SET door=(x=$2 AND y=$3),passage=false,project=NULL WHERE owner=$1",
        &[&owner, &x, &y],
    )
    .await
    .map_err(busy)?;
    tx.execute("UPDATE frontier_homes f SET level=j.level,cx=j.cx,cy=j.cy,door_x=j.door_x,door_y=j.door_y FROM home_projects j WHERE j.id=$1 AND f.owner=j.owner",&[&id]).await.map_err(busy)?;
    Ok(())
}
