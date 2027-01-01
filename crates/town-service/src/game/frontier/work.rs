use super::{
    Action, CENTER, Game, Result, busy, conflict, construction, farm, home, invalid, market,
    orders, world,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn resource(seed: u64, x: i32, y: i32, kind: u8) -> &'static str {
    match kind {
        0..=9 => "wood",
        10..=24 => "herb",
        25..=31 if !world::protected(x, y) && crate::hash01(seed ^ 0x49524f4e, x, y) < 0.2 => {
            "iron_ore"
        }
        _ => "stone",
    }
}

fn profession(item: &str) -> Option<&'static str> {
    match item {
        "wood" => Some("logging"),
        "stone" | "iron_ore" => Some("quarrying"),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    x: i32,
    y: i32,
    generation: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    work_id: Uuid,
}

pub(super) struct Actor<'a> {
    pub id: &'a str,
    pub world: String,
    pub seed: u64,
    pub x: i32,
    pub y: i32,
}

pub(super) async fn apply(tx: &Transaction<'_>, id: &str, action: Action) -> Result<Value> {
    let r = tx
        .query_opt(
            "SELECT world_id,x,y,seed,revision,
        coalesce((SELECT work_id FROM frontier_fishing_jobs WHERE worker=p.id),
                 (SELECT work_id FROM gather_nodes WHERE worker=p.id),
                 (SELECT job FROM farm_cells WHERE owner=p.id AND job IS NOT NULL),
                 (SELECT work_id FROM home_helpers WHERE worker=p.id AND left_ms IS NULL),
                 (SELECT work_id FROM frontier_public_helpers WHERE worker=p.id AND left_ms IS NULL)),
        EXISTS(SELECT FROM frontier_homes WHERE owner=p.id)
        FROM players p JOIN worlds w ON w.id=p.world_id WHERE p.id=$1 AND p.inside IS NULL",
            &[&id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if r.get::<_, i64>(4) != action.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新观察角色状态"));
    }
    let actor = Actor {
        id,
        world: r.get(0),
        seed: r.get::<_, i64>(3) as u64,
        x: r.get(1),
        y: r.get(2),
    };
    let work: Option<String> = r.get(5);
    let mut result = if matches!(action.kind.as_str(), "work.stop" | "home.leave") {
        let stop: Stop =
            serde_json::from_value(action.args).map_err(|_| invalid("需要作业编号"))?;
        if work != Some(stop.work_id.to_string()) {
            return Err(conflict("WORK_CHANGED", "作业已改变"));
        }
        if action.kind == "home.leave" {
            if !construction::leave(tx, id).await? {
                return Err(conflict("WORK_CHANGED", "当前没有帮工"));
            }
        } else {
            cancel(tx, id).await?;
        }
        json!({"stopped":stop.work_id})
    } else if work.is_some() {
        return Err(conflict("WORK_BUSY", "请先完成或停止当前作业"));
    } else if action.kind == "work.fish" {
        super::fishing::start(tx, &actor, action).await?
    } else if action.kind.starts_with("farm.") {
        farm::apply(tx, &actor, action).await?
    } else if matches!(
        action.kind.as_str(),
        "village.market.donate" | "village.market.build" | "village.market.upgrade"
    ) {
        super::village_market::build(tx, &actor, action).await?
    } else if action.kind.starts_with("village.market.") {
        return Err(invalid("未知集市工程操作"));
    } else if action.kind.starts_with("village.granary.") {
        super::granary::apply(tx, &actor, action).await?
    } else if action.kind.starts_with("village.facility.") {
        super::village_facilities::apply(tx, &actor, action).await?
    } else if action.kind == "home.expand" {
        construction::expand(tx, &actor, action).await?
    } else if action.kind == "village.project.assist" {
        super::public_works::assist(tx, &actor, action).await?
    } else if action.kind == "home.assist" {
        construction::assist(tx, &actor, action).await?
    } else if action.kind == "market.sell" {
        market::sell(tx, id, action).await?
    } else if matches!(action.kind.as_str(), "market.rent" | "market.renew") {
        market::rent(tx, &actor, action).await?
    } else if action.kind.starts_with("market.") {
        orders::apply(tx, &actor, action).await?
    } else if action.kind == "home.build" {
        if r.get::<_, bool>(6) {
            return Err(conflict("ALREADY_HOUSED", "已拥有住宅"));
        }
        home::build(tx, &actor, action).await?
    } else {
        gather(tx, &actor, action).await?
    };
    let after = tx
        .query_one(
            "UPDATE players SET revision=revision+1,last_seen=clock_timestamp()
        WHERE id=$1 RETURNING revision,view_epoch",
            &[&id],
        )
        .await
        .map_err(busy)?;
    result["revision"] = json!(after.get::<_, i64>(0));
    result["view_epoch"] = json!(after.get::<_, i64>(1));
    Ok(result)
}

pub(super) async fn cancel(tx: &Transaction<'_>, id: &str) -> Result<()> {
    construction::leave(tx, id).await?;
    super::public_works::leave(tx, id).await?;
    tx.execute("DELETE FROM frontier_fishing_jobs WHERE worker=$1", &[&id])
        .await
        .map_err(busy)?;
    tx.execute(
        "DELETE FROM farm_cells WHERE owner=$1 AND job IS NOT NULL",
        &[&id],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "UPDATE gather_nodes SET worker=NULL,work_id=NULL,item=NULL,duration_ms=NULL,finish_at=NULL
        WHERE worker=$1",
        &[&id],
    )
    .await
    .map_err(busy)?;
    Ok(())
}

pub(super) fn coord(v: i32) -> Result<i32> {
    if !(-CENTER..CENTER).contains(&v) {
        return Err(invalid("坐标越界"));
    }
    Ok(v + CENTER)
}

async fn gather(tx: &Transaction<'_>, p: &Actor<'_>, action: Action) -> Result<Value> {
    let node: Node =
        serde_json::from_value(action.args).map_err(|_| invalid("请提供资源坐标与代次"))?;
    let (x, y) = (coord(node.x)?, coord(node.y)?);
    if p.x.abs_diff(x) + p.y.abs_diff(y) != 1 {
        return Err(conflict("NOT_ADJACENT", "请站到资源旁边"));
    }
    world::lock_area(tx, &p.world, (x, y), (x, y)).await?;
    let overlays = world::overlays(tx, &p.world, (x, y), (x, y)).await?;
    let o = overlays.first();
    let c = world::cell(p.seed, x, y, o);
    let kind = c
        .object
        .filter(|_| {
            node.generation == o.map_or(1, |v| v.generation) && !o.is_some_and(|v| v.working)
        })
        .ok_or_else(|| conflict("NODE_CHANGED", "资源不可用，请刷新区块"))?;
    let item = resource(p.seed, x, y, kind);
    let row=tx.query_one("SELECT count(*)<frontier_inventory_limit($1) OR coalesce(bool_or(item=$2 AND quantity<=18 AND expires_at IS NULL),false),
        coalesce((SELECT gather_level(worked_ms) FROM gathering_skills WHERE owner=$1 AND profession=$3),0)
        FROM inventory_batches WHERE owner=$1 AND (expires_at IS NULL OR expires_at>clock_timestamp())",
        &[&p.id,&item,&profession(item)]).await.map_err(busy)?;
    if !row.get::<_, bool>(0) {
        return Err(conflict("BAG_FULL", "背包没有足够空间"));
    }
    let base = match item {
        "iron_ore" => 75_000,
        "herb" => 30_000,
        "stone" => 60_000,
        _ => 45_000,
    };
    let meal = if matches!(item, "wood" | "stone" | "iron_ore") {
        super::food::bonus(tx, p.id, "bread", 10).await?
    } else {
        0
    };
    let duration = base * (100 - (4 * row.get::<_, i32>(1) + meal).min(40)) / 100;
    let work_id = action.key.to_string();
    let r = tx
        .query_one(
            "INSERT INTO gather_nodes(world_id,x,y,worker,work_id,item,duration_ms,finish_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,clock_timestamp()+$7::integer*interval '1 millisecond')
        ON CONFLICT(world_id,x,y) DO UPDATE SET worker=excluded.worker,work_id=excluded.work_id,
        item=excluded.item,duration_ms=excluded.duration_ms,finish_at=excluded.finish_at
        RETURNING to_jsonb(finish_at)",
            &[&p.world, &x, &y, &p.id, &work_id, &item, &duration],
        )
        .await
        .map_err(busy)?;
    Ok(
        json!({"work_id":work_id,"item":item,"duration_ms":duration,"finish_at":r.get::<_,Value>(0)}),
    )
}

// Caller owns the player row. Every successful move cancels unfinished work;
// a disconnected player therefore keeps exactly one claim, never a repeat loop.
pub(super) async fn finish(tx: &Transaction<'_>, id: &str) -> Result<()> {
    // A restart must not turn a job that outlasted its lease into a reward.
    // Leave already-due work to normal settlement below.
    if let Some(row) = tx.query_opt(
        "WITH expired AS MATERIALIZED (
             SELECT resident,lease_until FROM resident_control
             WHERE resident=$1 AND mode='agent' AND lease_until<=clock_timestamp() FOR UPDATE
         )
         UPDATE resident_control c SET mode='paused',epoch=epoch+1,client_id=NULL,
             lease_until=NULL,updated_at=clock_timestamp()
         FROM expired e WHERE c.resident=e.resident
         RETURNING EXISTS(SELECT FROM gather_nodes WHERE worker=$1 AND finish_at<=e.lease_until)
            OR EXISTS(SELECT FROM frontier_fishing_jobs WHERE worker=$1 AND finish_at<=e.lease_until)
            OR EXISTS(SELECT FROM farm_cells WHERE owner=$1 AND job IS NOT NULL AND finish_at<=e.lease_until)",
        &[&id],
    ).await.map_err(busy)? {
        if !row.get::<_,bool>(0) {
            cancel(tx, id).await?;
        }
        tx.execute("UPDATE players SET revision=revision+1 WHERE id=$1", &[&id])
            .await.map_err(busy)?;
    }
    construction::finish(tx, id).await?;
    super::public_works::finish(tx, id).await?;
    farm::finish(tx, id).await?;
    super::fishing::finish(tx, id).await?;
    super::processing::finish(tx, id).await?;
    super::commission::finish(tx, id).await?;
    super::production::finish(tx, id).await?;
    let Some(r) = tx
        .query_opt(
            "SELECT n.item,n.work_id,n.duration_ms,n.generation,n.x,n.y,w.seed,
        floor(extract(epoch FROM n.finish_at)/7200)::int,
        p.world_id=n.world_id AND p.inside IS NULL AND abs(p.x-n.x)+abs(p.y-n.y)=1
        FROM gather_nodes n JOIN worlds w ON w.id=n.world_id JOIN players p ON p.id=n.worker
        WHERE worker=$1 AND finish_at<=clock_timestamp() FOR UPDATE OF n",
            &[&id],
        )
        .await
        .map_err(busy)?
    else {
        return Ok(());
    };
    if !r.get::<_, bool>(8) {
        return cancel(tx, id).await;
    }
    let item: String = r.get(0);
    let key: String = r.get(1);
    let duration = i64::from(r.get::<_, i32>(2));
    let seed: i64 = r.get(6);
    let period: i32 = r.get(7);
    let roll = crate::hash01(
        seed as u64 ^ r.get::<_, i64>(3) as u64 ^ (period as u64).rotate_left(32),
        r.get(4),
        r.get(5),
    );
    let amount = match item.as_str() {
        "iron_ore" => 1 + i32::from(roll < 0.5),
        "herb" => 1 + i32::from(world::weather(seed, period) == "fog" && roll < 0.1),
        _ => 2,
    };
    let batch = tx
        .query_opt(
            "UPDATE inventory_batches SET quantity=quantity+$3
        WHERE id=(SELECT id FROM inventory_batches WHERE owner=$1 AND item=$2
        AND expires_at IS NULL AND quantity+$3<=20 ORDER BY quantity DESC,id LIMIT 1)
        RETURNING id",
            &[&id, &item, &amount],
        )
        .await
        .map_err(busy)?;
    let batch_id = if let Some(b) = batch {
        b.get::<_, String>(0)
    } else {
        let b = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO inventory_batches(id,owner,item,quantity,source_key)
            VALUES($1,$2,$3,$4,$5)",
            &[&b, &id, &item, &amount, &key],
        )
        .await
        .map_err(busy)?;
        b
    };
    tx.execute(
        "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
        &[&id, &key, &batch_id, &item, &amount],
    )
    .await
    .map_err(busy)?;
    tx.execute("UPDATE field_trips SET gains=jsonb_set(gains,ARRAY[$2::text],to_jsonb(coalesce((gains->>$2)::int,0)+$3::int)),job=NULL,wake=now() WHERE owner=$1 AND job=$4 AND status='running'", &[&id,&item,&amount,&key]).await.map_err(busy)?;
    if let Some(job) = profession(&item) {
        tx.execute("INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,$2,$3)
            ON CONFLICT(owner,profession) DO UPDATE SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms",
            &[&id,&job,&duration]).await.map_err(busy)?;
    }
    tx.execute("UPDATE gather_nodes SET worker=NULL,work_id=NULL,item=NULL,duration_ms=NULL,finish_at=NULL,
        regrow_at=finish_at+CASE item WHEN 'iron_ore' THEN interval '6 hours' ELSE interval '2 hours' END
        WHERE worker=$1",&[&id]).await.map_err(busy)?;
    tx.execute("UPDATE players SET revision=revision+1 WHERE id=$1", &[&id])
        .await
        .map_err(busy)?;
    Ok(())
}

pub(super) fn schedule(game: Game) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(err) = tick(&game).await {
                eprintln!("frontier gathering: {}", err.1);
            }
        }
    });
}

async fn tick(game: &Game) -> Result<()> {
    let mut db = game.pool.get().await.map_err(busy)?;
    let due = db
        .query(
            "SELECT worker FROM (SELECT worker,finish_at FROM gather_nodes WHERE finish_at<=now()
              UNION ALL SELECT resident,lease_until FROM resident_control WHERE mode='agent' AND lease_until<=now()
              UNION ALL SELECT owner,finishes_at FROM frontier_processing_jobs WHERE NOT settled AND finishes_at<=now()
              UNION ALL SELECT worker,finishes_at FROM frontier_commissions WHERE status='running' AND finishes_at<=now()
              UNION ALL SELECT owner,finishes_at FROM frontier_production_jobs WHERE NOT settled AND finishes_at<=now()
              UNION ALL SELECT owner,close_at FROM frontier_commissions WHERE status='open' AND close_at<=now()
              UNION ALL SELECT worker,finish_at FROM frontier_fishing_jobs WHERE finish_at<=now()
              UNION ALL SELECT h.worker,to_timestamp(j.due_ms/1000.0) FROM frontier_public_helpers h
                JOIN frontier_public_projects j ON j.id=h.project WHERE h.left_ms IS NULL AND j.due_ms<=(SELECT construction_ms())
              UNION ALL SELECT owner,finish_at FROM farm_cells WHERE job IS NOT NULL AND finish_at<=now()
              UNION ALL SELECT owner,to_timestamp(due_ms/1000.0) FROM home_projects
                WHERE completed_ms IS NULL AND due_ms<=(SELECT construction_ms())) due
             ORDER BY finish_at LIMIT 64",
            &[],
        )
        .await
        .map_err(busy)?;
    for row in due {
        let id: String = row.get(0);
        let tx = db.transaction().await.map_err(busy)?;
        if tx
            .query_opt(
                "SELECT id FROM players WHERE id=$1 FOR UPDATE SKIP LOCKED",
                &[&id],
            )
            .await
            .map_err(busy)?
            .is_some()
        {
            finish(&tx, &id).await?;
        }
        tx.commit().await.map_err(busy)?;
        let _ = game.updates.send(Some((id.clone(), id)));
    }
    let due=db.query("SELECT world_id,x,y FROM gather_nodes WHERE regrow_at<=now() ORDER BY regrow_at LIMIT 64",
        &[]).await.map_err(busy)?;
    for row in due {
        let world: String = row.get(0);
        let (x, y) = (row.get::<_, i32>(1), row.get::<_, i32>(2));
        let tx = db.transaction().await.map_err(busy)?;
        world::lock_area(&tx, &world, (x, y), (x, y)).await?;
        tx.execute("WITH occupied AS (SELECT EXISTS(SELECT FROM players WHERE world_id=$1 AND x=$2 AND y=$3 AND inside IS NULL)
            OR EXISTS(SELECT FROM home_cells WHERE world_id=$1 AND x=$2 AND y=$3)
            OR EXISTS(SELECT FROM farm_cells WHERE world_id=$1 AND x=$2 AND y=$3)
            OR EXISTS(SELECT FROM terrain_overlays WHERE world_id=$1 AND x=$2 AND y=$3) AS blocked)
            UPDATE gather_nodes SET generation=generation+CASE WHEN blocked THEN 0 ELSE 1 END,
            regrow_at=CASE WHEN blocked THEN now()+interval '60 seconds' END FROM occupied
            WHERE world_id=$1 AND x=$2 AND y=$3 AND regrow_at<=now()",&[&world,&x,&y]).await.map_err(busy)?;
        tx.commit().await.map_err(busy)?;
    }
    Ok(())
}
