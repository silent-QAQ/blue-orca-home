use super::{
    Action, CENTER, Game, Reply, Result, busy, conflict, home, invalid, work::Actor, world,
};
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
mod site;
pub(super) use site::{expand, preview};

const HOUR: i64 = 3_600_000;
const STEPS: [i64; 5] = [20, 80, 200, 450, 900];
fn level(ms: i64) -> i64 {
    STEPS.partition_point(|xp| *xp <= ms / (HOUR / 2)) as i64
}
pub(super) async fn clock(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx
        .query_one("SELECT construction_ms()", &[])
        .await
        .map_err(busy)?
        .get(0))
}

// Integrate in hundredths of a work millisecond. Only a level crossing
// changes the rate while the set of helpers is fixed.
pub(super) fn progress(mut left: i64, skills: &[i64], limit: i64) -> (i64, i64, i64) {
    let mut elapsed = 0;
    loop {
        let mut rate = 100;
        let mut span = i64::MAX;
        for ms in skills {
            let xp_ms = ms + elapsed;
            let rank = level(xp_ms);
            rate += 60 + 20 * rank;
            if let Some(next) = STEPS.get(rank as usize) {
                span = span.min(next * (HOUR / 2) - xp_ms);
            }
        }
        if left == 0 || elapsed >= limit {
            return (elapsed, left, rate);
        }
        let step = span.min(limit - elapsed).min((left + rate - 1) / rate);
        left = (left - step * rate).max(0);
        elapsed += step;
    }
}

pub(super) async fn credit(tx: &Transaction<'_>, who: &str, ms: i64) -> Result<()> {
    tx.execute("INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,'building',$2)
        ON CONFLICT(owner,profession) DO UPDATE SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms",&[&who,&ms]).await.map_err(busy)?;
    Ok(())
}

// Project row serializes all changes to the crew. Never wait for another
// resident while holding a project lock: their request may need this project.
async fn advance(
    tx: &Transaction<'_>,
    id: &str,
    change: Option<(&str, Option<&str>)>,
) -> Result<Value> {
    let r=tx.query_opt("SELECT owner,updated_ms,remaining FROM home_projects WHERE id=$1 AND completed_ms IS NULL FOR UPDATE",&[&id]).await.map_err(busy)?.ok_or_else(||conflict("PROJECT_CLOSED","工程已结束"))?;
    let owner: &str = r.get(0);
    let last: i64 = r.get(1);
    let now = clock(tx).await?.max(last);
    let crew=tx.query("SELECT worker,initial_skill_ms+worked_ms FROM home_helpers WHERE project=$1 AND left_ms IS NULL ORDER BY worker",&[&id]).await.map_err(busy)?;
    let skills: Vec<i64> = crew.iter().map(|h| h.get(1)).collect();
    let (dt, left, _) = progress(r.get(2), &skills, now - last);
    let at = last + dt;
    if left == 0 && change.is_some() {
        return Err(conflict("PROJECT_CLOSED", "工程已完成，请刷新状态"));
    }
    if dt > 0 {
        credit(tx, owner, dt).await?;
        for h in &crew {
            credit(tx, h.get(0), dt).await?;
        }
        tx.execute(
            "UPDATE home_helpers SET worked_ms=worked_ms+$2 WHERE project=$1 AND left_ms IS NULL",
            &[&id, &dt],
        )
        .await
        .map_err(busy)?;
    }
    if let Some((worker, work)) = change {
        if let Some(key) = work {
            let prior = skill(tx,worker).await? + tx.query_opt("SELECT greatest(0,least(due_ms,$2)-updated_ms) FROM home_projects WHERE owner=$1 AND completed_ms IS NULL",&[&worker,&at]).await.map_err(busy)?.map_or(0,|r|r.get::<_,i64>(0));
            tx.execute("INSERT INTO home_helpers(worker,work_id,project,joined_ms,initial_skill_ms) VALUES($1,$2,$3,$4,$5)",&[&worker,&key,&id,&at,&prior]).await.map_err(busy)?;
        } else {
            tx.execute("UPDATE home_helpers SET left_ms=$3 WHERE project=$1 AND worker=$2 AND left_ms IS NULL",&[&id,&worker,&at]).await.map_err(busy)?;
        }
    }
    let active=tx.query("SELECT worker,initial_skill_ms+worked_ms FROM home_helpers WHERE project=$1 AND left_ms IS NULL ORDER BY worker",&[&id]).await.map_err(busy)?;
    let current: Vec<i64> = active.iter().map(|r| r.get(1)).collect();
    let rate = progress(left, &current, 0).2;
    let due = at + progress(left, &current, i64::MAX).0;
    tx.execute("UPDATE home_projects SET updated_ms=$2,remaining=$3,due_ms=$4,owner_worked_ms=owner_worked_ms+$5,
        completed_ms=CASE WHEN $3::bigint=0 THEN $2::bigint END WHERE id=$1",&[&id,&at,&left,&due,&dt]).await.map_err(busy)?;
    if left == 0 {
        site::complete(tx, id, owner, at).await?;
    }
    let helpers: Vec<_> = active.iter().map(|r| r.get::<_, &str>(0)).collect();
    Ok(
        json!({"project_id":id,"remaining_work_ms":(left+99)/100,"effective_rate_percent":rate,"finish_at_ms":due,"helpers":helpers}),
    )
}
pub(super) async fn skill(tx: &Transaction<'_>, who: &str) -> Result<i64> {
    Ok(tx
        .query_opt(
            "SELECT worked_ms FROM gathering_skills WHERE owner=$1 AND profession='building'",
            &[&who],
        )
        .await
        .map_err(busy)?
        .map_or(0, |r| r.get(0)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    project_id: Uuid,
}
pub(super) async fn assist(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let q: Project = serde_json::from_value(a.args).map_err(|_| invalid("需要施工项目编号"))?;
    let id = q.project_id.to_string();
    let key = a.key.to_string();
    let r=tx.query_opt("SELECT j.owner,j.cx,j.cy,j.level FROM home_projects j JOIN frontier_homes f USING(owner) WHERE j.id=$1 AND f.world_id=$2 AND j.completed_ms IS NULL FOR UPDATE OF j",&[&id,&p.world]).await.map_err(busy)?.ok_or_else(||conflict("PROJECT_CLOSED","无可用工程"))?;
    if r.get::<_, &str>(0) == p.id {
        return Err(conflict("SELF_HELP", "房主不能重复报名帮工"));
    }
    if !site::near(p, r.get(1), r.get(2), r.get(3)) {
        return Err(conflict("NOT_AT_SITE", "请到工地边界或正交相邻格"));
    }
    let mut result = advance(tx, &id, Some((p.id, Some(&key)))).await?;
    result["work_id"] = json!(key);
    Ok(result)
}
pub(super) async fn stays_on_site(
    tx: &Transaction<'_>,
    worker: &str,
    x: i32,
    y: i32,
) -> Result<bool> {
    Ok(tx.query_one("SELECT EXISTS(SELECT FROM home_helpers h JOIN home_projects j ON j.id=h.project
        WHERE h.worker=$1 AND h.left_ms IS NULL AND greatest(0,j.cx-j.level-2-$2::int,$2-j.cx-j.level-1)
          +greatest(0,j.cy-j.level-2-$3::int,$3-j.cy-j.level-1)<=1)",&[&worker,&x,&y]).await.map_err(busy)?.get(0))
}

pub(super) async fn leave(tx: &Transaction<'_>, worker: &str) -> Result<bool> {
    let Some(r) = tx
        .query_opt(
            "SELECT project FROM home_helpers WHERE worker=$1 AND left_ms IS NULL",
            &[&worker],
        )
        .await
        .map_err(busy)?
    else {
        return Ok(false);
    };
    advance(tx, r.get(0), Some((worker, None))).await?;
    Ok(true)
}

pub(super) async fn finish(tx: &Transaction<'_>, who: &str) -> Result<()> {
    let rows=tx.query("SELECT id FROM home_projects WHERE completed_ms IS NULL AND due_ms<=construction_ms() AND (owner=$1 OR id IN (SELECT project FROM home_helpers WHERE worker=$1 AND left_ms IS NULL)) ORDER BY id FOR UPDATE",&[&who]).await.map_err(busy)?;
    for r in rows {
        advance(tx, r.get(0), None).await?;
    }
    Ok(())
}

pub(super) async fn describe(tx: &Transaction<'_>, who: &str, data: &mut Value) -> Result<()> {
    let rows=tx.query("SELECT j.id,j.owner,j.level,j.started_ms,j.cx,j.cy,j.door_x,j.door_y,h.work_id,j.updated_ms,j.remaining,j.due_ms FROM home_projects j LEFT JOIN home_helpers h ON h.project=j.id AND h.worker=$1 AND h.left_ms IS NULL WHERE j.completed_ms IS NULL AND (j.owner=$1 OR h.worker=$1) ORDER BY j.id FOR SHARE OF j",&[&who]).await.map_err(busy)?;
    let mut pending_ms = 0;
    for r in rows {
        let project: &str = r.get(0);
        let crew=tx.query("SELECT worker,initial_skill_ms+worked_ms FROM home_helpers WHERE project=$1 AND left_ms IS NULL ORDER BY worker",&[&project]).await.map_err(busy)?;
        let helpers: Vec<_> = crew.iter().map(|h| h.get::<_, &str>(0)).collect();
        let skills: Vec<i64> = crew.iter().map(|h| h.get(1)).collect();
        let (elapsed, left, rate) = progress(
            r.get(10),
            &skills,
            (clock(tx).await? - r.get::<_, i64>(9)).max(0),
        );
        pending_ms += elapsed;
        let mut info = json!({"project_id":project,"remaining_work_ms":(left+99)/100,"effective_rate_percent":rate,"helpers":helpers,"finish_at_ms":r.get::<_,i64>(11)});
        info["level"] = json!(r.get::<_, i32>(2));
        info["started_at_ms"] = json!(r.get::<_, i64>(3));
        for (i, key) in ["cx", "cy", "door_x", "door_y"].iter().enumerate() {
            info[*key] = json!(r.get::<_, i32>(4 + i) - CENTER);
        }
        if r.get::<_, &str>(1) == who {
            data["home"]["construction"] = info;
        } else {
            info["work_id"] = json!(r.get::<_, &str>(8));
            info["type"] = json!("home.assist");
            data["work"] = info;
            data["allowed_actions"] = json!([
                "appearance.publish",
                "move.step",
                "move.teleport",
                "work.stop",
                "home.leave"
            ]);
        }
    }
    if data["work"].is_null() {
        if data["home"]["level"].as_i64().is_some_and(|l| l < 16)
            && data["home"]["construction"].is_null()
        {
            data["allowed_actions"]
                .as_array_mut()
                .unwrap()
                .push(json!("home.expand"));
        }
        data["allowed_actions"]
            .as_array_mut()
            .unwrap()
            .push(json!("home.assist"));
    }
    let ms = skill(tx, who).await? + pending_ms;
    data["skills"]["building"] = json!({"worked_ms":ms,"xp":ms/(HOUR/2),"level":level(ms)});
    Ok(())
}
