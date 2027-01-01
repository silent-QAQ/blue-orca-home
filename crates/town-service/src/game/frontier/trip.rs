use super::{Action, CENTER, Game, Result, busy, conflict, invalid, lock_profile, work, world};
use deadpool_postgres::Transaction;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use uuid::Uuid;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    area: [i32; 4],
    targets: BTreeMap<String, i32>,
    seed: Option<Seed>,
    irrigate: Option<[i32; 2]>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Seed {
    crop: i16,
    version: i64,
    price: i32,
    wet: bool,
}

fn validate(args: &Value, origin: (i32, i32)) -> Result<()> {
    let plan: Plan =
        serde_json::from_value(args.clone()).map_err(|_| invalid("请指定区域和目标"))?;
    let [x, y, u, v] = plan.area;
    if let Some([a, b]) = plan.irrigate
        && (!plan.targets.contains_key("ditch") || !(x..=u).contains(&a) || !(y..=v).contains(&b))
    {
        return Err(invalid("引水目标必须是选区内的田格"));
    }
    let farming = ["till", "ditch", "sow", "harvest"]
        .iter()
        .any(|k| plan.targets.contains_key(*k));
    if farming && plan.targets.len() != 1
        || plan.seed.is_some() != plan.targets.contains_key("sow")
        || plan.seed.is_some_and(|s| s.price < 0)
    {
        return Err(invalid("请单独安排农务并确认种子价格"));
    }
    if x > u
        || y > v
        || x.abs_diff(u) >= 64
        || y.abs_diff(v) >= 64
        || plan.targets.is_empty() && (x != u || y != v)
        || plan.targets.iter().any(|(k, n)| {
            !matches!(
                k.as_str(),
                "wood"
                    | "stone"
                    | "iron_ore"
                    | "herb"
                    | "fish"
                    | "sow"
                    | "harvest"
                    | "till"
                    | "ditch"
            ) || !(1..=10000).contains(n)
        })
    {
        return Err(invalid("区域或数量无效"));
    }
    for (px, py) in [(x, y), (u, v)] {
        if work::coord(px)?.abs_diff(origin.0) > 80 || work::coord(py)?.abs_diff(origin.1) > 80 {
            return Err(invalid("请先靠近区域（80格以内）"));
        }
    }
    Ok(())
}

pub(super) async fn interrupt(tx: &Transaction<'_>, id: &str) -> Result<()> {
    let row=tx.query_opt("UPDATE field_trips SET status='paused',reason='MANUAL' WHERE owner=$1 AND status='running' RETURNING job", &[&id]).await.map_err(busy)?;
    if let Some(job) = row.and_then(|r| r.get::<_, Option<String>>(0)) {
        tx.execute(
            "DELETE FROM farm_cells WHERE owner=$1 AND job=$2",
            &[&id, &job],
        )
        .await
        .map_err(busy)?;
        tx.execute(
            "DELETE FROM frontier_fishing_jobs WHERE worker=$1 AND work_id=$2",
            &[&id, &job],
        )
        .await
        .map_err(busy)?;
        tx.execute("UPDATE gather_nodes SET worker=NULL,work_id=NULL,item=NULL,duration_ms=NULL,finish_at=NULL WHERE worker=$1 AND work_id=$2", &[&id,&job]).await.map_err(busy)?;
    }
    Ok(())
}

pub(super) async fn apply(tx: &Transaction<'_>, id: &str, a: Action) -> Result<Value> {
    let row = tx
        .query_one(
            "SELECT world_id,x,y,revision FROM players WHERE id=$1",
            &[&id],
        )
        .await
        .map_err(busy)?;
    let world: String = row.get(0);
    let start = a.kind == "trip.start";
    let trip = if start {
        a.key.to_string()
    } else {
        a.args["trip"]
            .as_str()
            .ok_or_else(|| invalid("缺少任务编号"))?
            .to_owned()
    };
    if matches!(
        a.kind.as_str(),
        "trip.enqueue" | "trip.remove" | "trip.up" | "trip.down"
    ) {
        let current = tx.query_opt("SELECT queue FROM field_trips WHERE owner=$1 AND trip=$2 AND world=$3 AND expires>now() AND status IN ('running','paused','full','unreachable') FOR UPDATE", &[&id,&trip,&world]).await.map_err(busy)?.ok_or_else(|| conflict("TRIP_CHANGED","请刷新当前任务"))?;
        let mut value: Value = current.get(0);
        let queue = value.as_array_mut().ok_or_else(|| invalid("队列异常"))?;
        if a.kind == "trip.enqueue" {
            if queue.len() >= 9 {
                return Err(conflict("QUEUE_FULL", "最多安排十项任务"));
            }
            validate(&a.args["plan"], (row.get(1), row.get(2)))?;
            queue.push(json!({"trip":a.key,"plan":a.args["plan"]}));
        } else {
            let idx = queue
                .iter()
                .position(|v| v["trip"] == a.args["entry"])
                .ok_or_else(|| conflict("TRIP_CHANGED", "排队项已变化"))?;
            if a.kind == "trip.remove" {
                queue.remove(idx);
            } else if a.kind == "trip.down" {
                if idx + 1 < queue.len() {
                    queue.swap(idx, idx + 1);
                }
            } else if idx > 0 {
                queue.swap(idx, idx - 1);
            }
        }
        tx.execute(
            "UPDATE field_trips SET queue=$2 WHERE owner=$1",
            &[&id, &value],
        )
        .await
        .map_err(busy)?;
    } else if start || a.kind == "trip.resume" {
        if start && row.get::<_, i64>(3) != a.expected_version {
            return Err(conflict("VERSION_CONFLICT", "请刷新"));
        }
        if occupied(tx, id).await? {
            return Err(conflict("WORK_BUSY", "请先停止当前作业"));
        }
        if start {
 validate(&a.args,(row.get(1),row.get(2)))?;
 if tx.execute("INSERT INTO field_trips(owner,trip,world,plan) VALUES($1,$2,$3,$4) ON CONFLICT(owner) DO UPDATE SET trip=$2,world=$3,plan=$4,queue='[]',gains='{}',status='running',reason=NULL,job=NULL,expires=now()+interval '8 hours',steps=0,wake=now() WHERE field_trips.status NOT IN ('running','paused','full','unreachable')", &[&id,&trip,&world,&a.args]).await.map_err(busy)?==0{return Err(conflict("TRIP_BUSY","请先取消现有任务"))}
 } else if tx.execute("UPDATE field_trips SET status='running',reason=NULL,wake=now(),job=NULL WHERE owner=$1 AND trip=$2 AND world=$3 AND expires>now() AND status IN ('paused','full','unreachable')", &[&id,&trip,&world]).await.map_err(busy)?==0{return Err(conflict("TRIP_CHANGED","任务无法继续"))}
    } else {
        if !matches!(a.kind.as_str(), "trip.pause" | "trip.cancel") {
            return Err(invalid("未知任务操作"));
        }
        if tx.query_opt("SELECT 1 FROM field_trips WHERE owner=$1 AND trip=$2 AND (status='running' OR ($3 AND status IN ('paused','full','unreachable')))", &[&id,&trip,&(a.kind=="trip.cancel")]).await.map_err(busy)?.is_none(){return Err(conflict("TRIP_CHANGED","任务已变化"))}
        interrupt(tx, id).await?;
        if a.kind == "trip.cancel" {
            tx.execute(
                "UPDATE field_trips SET status='cancelled',reason=NULL,queue='[]' WHERE owner=$1",
                &[&id],
            )
            .await
            .map_err(busy)?;
        }
    }
    tx.execute("UPDATE players SET revision=revision+1 WHERE id=$1", &[&id])
        .await
        .map_err(busy)?;
    Ok(json!({"trip":trip}))
}
async fn occupied(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    Ok(tx.query_opt("SELECT 1 WHERE EXISTS(SELECT FROM gather_nodes WHERE worker=$1) OR EXISTS(SELECT FROM frontier_fishing_jobs WHERE worker=$1) OR EXISTS(SELECT FROM farm_cells WHERE owner=$1 AND job IS NOT NULL) OR EXISTS(SELECT FROM home_helpers WHERE worker=$1 AND left_ms IS NULL) OR EXISTS(SELECT FROM frontier_public_helpers WHERE worker=$1 AND left_ms IS NULL)", &[&id]).await.map_err(busy)?.is_some())
}
async fn advance(tx: &Transaction<'_>, id: &str) -> Result<&'static str> {
    let Some(r)=tx.query_opt("SELECT t.plan,t.gains,p.x,p.y,p.revision,w.seed,p.world_id,t.expires<=now() OR t.steps>=3000,t.world=p.world_id AND coalesce(c.mode,'manual')='manual' FROM field_trips t JOIN players p ON p.id=t.owner JOIN worlds w ON w.id=p.world_id LEFT JOIN resident_control c ON c.resident=p.id WHERE t.owner=$1 AND t.status='running' AND t.wake<=now()", &[&id]).await.map_err(busy)? else{return Ok("skip")};
    if !r.get::<_, bool>(8) {
        interrupt(tx, id).await?;
        return Ok("paused");
    }
    if r.get::<_, bool>(7) {
        interrupt(tx, id).await?;
        return Ok("expired");
    }
    if occupied(tx, id).await? {
        return Ok("running");
    }
    let mut plan: Plan = serde_json::from_value(r.get(0)).map_err(|_| invalid("任务损坏"))?;
    let gains: Value = r.get(1);
    let origin: (i32, i32) = (r.get(2), r.get(3));
    let rev = r.get(4);
    let seed = r.get::<_, i64>(5) as u64;
    let world: String = r.get(6);
    let [x, y, u, v] = plan.area.map(|n| n + CENTER);
    let nav = plan.targets.is_empty();
    let irrigation = if let Some([a, b]) = plan.irrigate {
        let dest = (a + CENTER, b + CENTER);
        let field=tx.query_opt("SELECT wet FROM farm_cells WHERE owner=$1 AND world_id=$2 AND x=$3 AND y=$4 AND NOT ditch AND job IS NULL", &[&id,&world,&dest.0,&dest.1]).await.map_err(busy)?.ok_or_else(||conflict("NO_FIELD","目标田地已变化"))?;
        if field.get::<_, bool>(0) {
            return Ok("done");
        }
        let remaining = i64::from(plan.targets["ditch"]) - gains["ditch"].as_i64().unwrap_or(0);
        if remaining <= 0 {
            return Err(conflict("CHANNEL_LIMIT", "挖渠上限不足"));
        }
        Some((dest, remaining))
    } else {
        None
    };
    plan.targets
        .retain(|k, n| gains[k].as_i64().unwrap_or(0) < i64::from(*n));
    if nav && origin == (x, y) || !nav && plan.targets.is_empty() {
        return Ok("done");
    }
    let (ox, oy) = origin;
    let lo = ((ox - 96).max(0), (oy - 96).max(0));
    let hi = ((ox + 96).min(9999), (oy + 96).min(9999));
    let overlays: HashMap<_, _> = world::overlays(tx, &world, lo, hi)
        .await?
        .into_iter()
        .map(|o| ((o.x, o.y), o))
        .collect();
    let farm_kind = ["till", "ditch", "sow", "harvest"]
        .into_iter()
        .find(|k| plan.targets.contains_key(*k));
    let mut plots = std::collections::HashSet::new();
    if let Some(kind @ ("till" | "ditch")) = farm_kind {
        for a in x..=u {
            for b in y..=v {
                if a.abs_diff(ox) > 96 || b.abs_diff(oy) > 96 || world::protected(a, b) {
                    continue;
                }
                let o = overlays.get(&(a, b));
                let c = world::cell(seed, a, b, o);
                if !c.blocked
                    && (c.tile == 0 || kind == "ditch" && matches!(c.tile, 1 | 2 | 6))
                    && !o.is_some_and(|t| {
                        t.farm.is_some()
                            || t.working
                            || t.market.is_some()
                            || t.facility.is_some()
                            || t.entry
                            || t.dwelling.is_some()
                            || t.project.is_some()
                    })
                {
                    plots.insert((a, b));
                }
            }
        }
        if let Some((dest, remaining)) = irrigation {
            // Search backwards from the dry field. Only build the source-side
            // endpoint, then use the committed wet channel on the next tick.
            let wet:std::collections::HashSet<(i32,i32)>=tx.query("SELECT x,y FROM farm_cells WHERE world_id=$1 AND wet AND job IS NULL AND x BETWEEN $2 AND $3 AND y BETWEEN $4 AND $5", &[&world,&x,&u,&y,&v]).await.map_err(busy)?.into_iter().map(|r|(r.get(0),r.get(1))).collect();
            let mut frontier = VecDeque::from([(dest, 0_i64)]);
            let mut visited = std::collections::HashSet::from([dest]);
            let mut next = None;
            'search: while let Some(((a, b), depth)) = frontier.pop_front() {
                for pos @ (px, py) in [(a - 1, b), (a + 1, b), (a, b - 1), (a, b + 1)] {
                    if !(x..=u).contains(&px)
                        || !(y..=v).contains(&py)
                        || px.abs_diff(ox) > 96
                        || py.abs_diff(oy) > 96
                    {
                        continue;
                    }
                    let tile = world::cell(seed, px, py, overlays.get(&pos)).tile;
                    if depth > 0 && (wet.contains(&pos) || matches!(tile, 3 | 4)) {
                        if depth > remaining {
                            return Err(conflict("CHANNEL_LIMIT", "挖渠上限不足"));
                        }
                        next = Some((a, b));
                        break 'search;
                    }
                    if plots.contains(&pos) && visited.insert(pos) {
                        frontier.push_back((pos, depth + 1));
                    }
                }
            }
            plots.clear();
            plots.insert(next.ok_or_else(|| conflict("NO_CHANNEL", "没有连通路线"))?);
        }
        if plots.is_empty() {
            return Ok("unreachable");
        }
    } else if let Some(kind) = farm_kind {
        let fields=tx.query("SELECT x,y,plant,wet,floor(extract(epoch FROM statement_timestamp())*1000)::bigint FROM farm_cells WHERE world_id=$1 AND owner=$2 AND NOT ditch AND job IS NULL AND x BETWEEN $3 AND $4 AND y BETWEEN $5 AND $6", &[&world,&id,&x,&u,&y,&v]).await.map_err(busy)?;
        for field in fields {
            let plant: Option<Value> = field.get(2);
            let wet: bool = field.get(3);
            let eligible = match (&plan.seed, plant) {
                (Some(quote), None) => wet == quote.wet,
                (None, Some(crop)) => {
                    super::farm::task_projection(crop, seed as i64, wet, field.get(4))?["status"]
                        == "ready"
                }
                _ => false,
            };
            if eligible {
                plots.insert((field.get::<_, i32>(0), field.get::<_, i32>(1)));
            }
        }
        if plots.is_empty() {
            return Ok(if gains[kind].as_i64().unwrap_or(0) > 0 {
                "done"
            } else {
                "unreachable"
            });
        }
    }
    let mut q = VecDeque::from([(origin, None::<(i32, i32)>)]);
    let mut seen = std::collections::HashSet::from([origin]);
    while let Some(((cx, cy), first)) = q.pop_front() {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)] {
            if dx == 0 && dy == 0 && farm_kind.is_none() {
                continue;
            }
            let pos @ (a, b) = (cx + dx, cy + dy);
            if !(lo.0..=hi.0).contains(&a) || !(lo.1..=hi.1).contains(&b) {
                continue;
            }
            let o = overlays.get(&pos);
            let cell = world::cell(seed, a, b, o);
            let fishing = plan.targets.contains_key("fish")
                && matches!(cell.tile, 3 | 4)
                && world::natural_water(seed, a, b)
                && !o.is_some_and(|v| v.farm.is_some())
                && !world::cell(seed, cx, cy, overlays.get(&(cx, cy))).blocked;
            let target = if farm_kind.is_some() {
                plots.contains(&pos)
            } else if nav {
                pos == (x, y) && !cell.blocked
            } else {
                (x..=u).contains(&a)
                    && (y..=v).contains(&b)
                    && (fishing
                        || (!o.is_some_and(|n| n.working)
                            && cell.object.is_some_and(|k| {
                                plan.targets.contains_key(work::resource(seed, a, b, k))
                            })))
            };
            if target {
                let key = Uuid::new_v4();
                if let Some((dx, dy)) = first.or(nav.then_some((dx, dy))) {
                    world::apply(
                        tx,
                        id,
                        Action {
                            key,
                            kind: "move.step".into(),
                            expected_version: rev,
                            args: json!({"dx":dx,"dy":dy}),
                        },
                    )
                    .await?;
                } else {
                    let mut args = json!({"x":a-CENTER,"y":b-CENTER});
                    if let Some(operation) = farm_kind {
                        if let Some(quote) = &plan.seed {
                            if tx.query_opt("SELECT 1 FROM prices WHERE id=$1 AND crop_version=$2 AND seed=$3 AND wet=$4 FOR SHARE", &[&quote.crop,&quote.version,&quote.price,&quote.wet]).await.map_err(busy)?.is_none(){return Err(conflict("PRICE_CHANGED","请重新确认种子报价"))}
                            args["crop"] = json!(quote.crop);
                            args["crop_version"] = json!(quote.version);
                        }
                        work::apply(
                            tx,
                            id,
                            Action {
                                key,
                                kind: format!("farm.{operation}"),
                                expected_version: rev,
                                args,
                            },
                        )
                        .await?;
                        if matches!(operation, "till" | "ditch") {
                            tx.execute(
                                "UPDATE field_trips SET steps=steps+1,job=$2 WHERE owner=$1",
                                &[&id, &key.to_string()],
                            )
                            .await
                            .map_err(busy)?;
                            return Ok("running");
                        }
                        if operation == "harvest" {
                            super::super::community::learn(tx, id, "harvest").await?;
                        }
                        tx.execute("UPDATE field_trips SET steps=steps+1,gains=jsonb_set(gains,ARRAY[$2::text],to_jsonb(coalesce((gains->>$2)::int,0)+1)) WHERE owner=$1", &[&id,&operation]).await.map_err(busy)?;
                        return Ok("running");
                    }
                    let kind = if fishing {
                        "work.fish"
                    } else {
                        args["generation"] = json!(o.map_or(1, |n| n.generation));
                        "work.gather"
                    };
                    work::apply(
                        tx,
                        id,
                        Action {
                            key,
                            kind: kind.into(),
                            expected_version: rev,
                            args,
                        },
                    )
                    .await?;
                    tx.execute(
                        "UPDATE field_trips SET job=$2 WHERE owner=$1",
                        &[&id, &key.to_string()],
                    )
                    .await
                    .map_err(busy)?;
                }
                tx.execute(
                    "UPDATE field_trips SET steps=steps+1 WHERE owner=$1",
                    &[&id],
                )
                .await
                .map_err(busy)?;
                return Ok("running");
            }
            if !cell.blocked && seen.insert(pos) {
                q.push_back((pos, first.or(Some((dx, dy)))))
            }
        }
    }
    Ok("unreachable")
}
async fn run(g: &Game, id: &str) -> Result<()> {
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock_profile(&tx, id).await?;
    work::finish(&tx, id).await?;
    tx.batch_execute("SAVEPOINT before_trip")
        .await
        .map_err(busy)?;
    let mut reason: Option<&str> = None;
    let status = match advance(&tx, id).await {
        Ok("skip") => return Ok(()),
        Ok(s) => s,
        Err(e) => {
            tx.batch_execute("ROLLBACK TO before_trip")
                .await
                .map_err(busy)?;
            reason = Some(e.1);
            match e.1 {
                "BAG_FULL" => "full",
                "INSUFFICIENT_FUNDS" | "PRICE_CHANGED" | "NO_FIELD" | "WATER_MISMATCH"
                | "NOT_EMPTY" | "NO_CROP" | "NOT_READY" | "NO_PERMISSION" | "NO_DEEDS"
                | "CHANNEL_LIMIT" | "NO_CHANNEL" | "WATER_CONFLICT" | "SITE_OCCUPIED"
                | "UNSUITABLE_LAND" => "paused",
                "NOT_FISHABLE" => "unreachable",
                "COOLDOWN" | "NODE_CHANGED" | "BLOCKED" => "running",
                _ => return Err(e),
            }
        }
    };
    reason = match status {
        "paused" => Some(reason.unwrap_or("CONTROL_CHANGED")),
        "expired" => Some("LIMIT_REACHED"),
        "unreachable" => Some(reason.unwrap_or("NO_TARGET")),
        "full" => Some("BAG_FULL"),
        _ => None,
    };
    // The player lock serializes queue edits, completion and promotion.
    let promoted = status == "done"
        && tx
            .execute(
                "UPDATE field_trips SET trip=queue->0->>'trip',plan=queue->0->'plan',queue=queue-0,
         gains='{}',job=NULL,steps=0,wake=now() WHERE owner=$1 AND jsonb_array_length(queue)>0",
                &[&id],
            )
            .await
            .map_err(busy)?
            == 1;
    if status != "running" {
        tx.execute("UPDATE players SET revision=revision+1 WHERE id=$1", &[&id])
            .await
            .map_err(busy)?;
    }
    if !promoted {
        tx.execute("UPDATE field_trips SET status=$2,reason=$3,queue=CASE WHEN $2='expired' THEN '[]'::jsonb ELSE queue END,wake=least(expires,coalesce((SELECT finish_at FROM farm_cells WHERE owner=$1 AND job IS NOT NULL),(SELECT finish_at FROM gather_nodes WHERE worker=$1),(SELECT finish_at FROM frontier_fishing_jobs WHERE worker=$1 AND finish_at>now()),clock_timestamp()+interval '900 milliseconds')) WHERE owner=$1", &[&id,&status,&reason]).await.map_err(busy)?;
    }
    tx.commit().await.map_err(busy)?;
    let _ = g.updates.send(Some((id.into(), id.into())));
    Ok(())
}
pub(super) fn schedule(g: Game) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let rows = {
                let Ok(db) = g.pool.get().await else { continue };
                db.query("SELECT owner FROM field_trips WHERE status='running' AND wake<=now() ORDER BY wake LIMIT 32",&[]).await
            };
            if let Ok(rows) = rows {
                for r in rows {
                    if let Err(e) = run(&g, r.get(0)).await {
                        eprintln!("field trip: {}", e.1)
                    }
                }
            }
        }
    });
}
