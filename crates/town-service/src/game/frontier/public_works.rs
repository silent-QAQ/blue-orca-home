use super::{Action, Result, busy, conflict, construction, invalid, work::Actor};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Site {
    kind: String,
}

pub(super) async fn assist(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let s: Site = serde_json::from_value(a.args).map_err(|_| invalid("请指定公共工程类型"))?;
    if !matches!(s.kind.as_str(), "market" | "meeting" | "plaza" | "granary") {
        return Err(invalid("未知公共工程类型"));
    }
    let v = tx
        .query_opt(
            "SELECT v.id FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
        WHERE m.resident=$1 AND v.world_id=$2 FOR UPDATE OF v",
            &[&p.id, &p.world],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NO_VILLAGE", "仅本村成员可参加公共工程"))?;
    let village: &str = v.get(0);
    let r=tx.query_opt("SELECT x,y,width,height,level,floor(extract(epoch FROM ready_at)*1000)::bigint FROM (
        SELECT x,y,8 AS width,6 AS height,level,ready_at FROM frontier_village_markets WHERE village=$1 AND $2='market'
        UNION ALL SELECT x,y,size,size,level,ready_at FROM frontier_village_facilities WHERE village=$1 AND kind=$2
        ) site", &[&village,&s.kind]).await.map_err(busy)?.ok_or_else(closed)?;
    let (x, y, w, h, level, due): (i32, i32, i32, i32, i32, i64) =
        (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
    if (p.x - p.x.clamp(x, x + w - 1)).abs() + (p.y - p.y.clamp(y, y + h - 1)).abs() > 1 {
        return Err(conflict("NOT_AT_SITE", "请到公共工地内或正交相邻格"));
    }
    if due <= construction::clock(tx).await? {
        return Err(closed());
    }
    let id = Uuid::new_v4().to_string();
    let duration = i64::from(level) * 7_200_000;
    let project:String=tx.query_one("INSERT INTO frontier_public_projects(id,village,kind,level,updated_ms,remaining,due_ms)
        VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(village,kind,level) DO UPDATE SET village=excluded.village RETURNING id",
        &[&id,&village,&s.kind,&level,&(due-duration),&(duration*100),&due]).await.map_err(busy)?.get(0);
    let key = a.key.to_string();
    let mut result = advance(tx, &project, Some((p.id, Some(&key)))).await?;
    result["work_id"] = json!(key);
    Ok(result)
}

async fn advance(
    tx: &Transaction<'_>,
    id: &str,
    change: Option<(&str, Option<&str>)>,
) -> Result<Value> {
    let r=tx.query_one("SELECT village,kind,level,updated_ms,remaining FROM frontier_public_projects WHERE id=$1 FOR UPDATE",
        &[&id]).await.map_err(busy)?;
    let (v, kind, level, last): (&str, &str, i32, i64) = (r.get(0), r.get(1), r.get(2), r.get(3));
    let now = construction::clock(tx).await?.max(last);
    let crew = roster(tx, id).await?;
    let skills: Vec<i64> = crew.iter().map(|h| h.get(1)).collect();
    let (dt, left, _) = construction::progress(r.get(4), &skills, now - last);
    let at = last + dt;
    if left == 0 && change.is_some_and(|(_, key)| key.is_some()) {
        return Err(closed());
    }
    // Credit actual time at the site, including disconnects, but never time after completion.
    if dt > 0 {
        for h in &crew {
            construction::credit(tx, h.get(0), dt).await?;
        }
        tx.execute("UPDATE frontier_public_helpers SET worked_ms=worked_ms+$2 WHERE project=$1 AND left_ms IS NULL", &[&id,&dt]).await.map_err(busy)?;
    }
    if left == 0 {
        tx.execute(
            "UPDATE frontier_public_helpers SET left_ms=$2 WHERE project=$1 AND left_ms IS NULL",
            &[&id, &at],
        )
        .await
        .map_err(busy)?;
    } else if let Some((worker, key)) = change {
        if let Some(key) = key {
            let skill = construction::skill(tx, worker).await?;
            tx.execute("INSERT INTO frontier_public_helpers(work_id,project,worker,joined_ms,initial_skill_ms) VALUES($1,$2,$3,$4,$5)",
                &[&key,&id,&worker,&at,&skill]).await.map_err(busy)?;
        } else {
            tx.execute("UPDATE frontier_public_helpers SET left_ms=$3 WHERE worker=$1 AND project=$2 AND left_ms IS NULL", &[&worker,&id,&at]).await.map_err(busy)?;
        }
    }
    let active = roster(tx, id).await?;
    let skills: Vec<i64> = active.iter().map(|h| h.get(1)).collect();
    let due = at + construction::progress(left, &skills, i64::MAX).0;
    tx.execute(
        "UPDATE frontier_public_projects SET updated_ms=$2,remaining=$3,due_ms=$4 WHERE id=$1",
        &[&id, &at, &left, &due],
    )
    .await
    .map_err(busy)?;
    if kind == "market" {
        tx.execute("UPDATE frontier_village_markets SET ready_at=to_timestamp($3::bigint::double precision/1000),
            opened_at=CASE WHEN level=1 THEN to_timestamp($3::bigint::double precision/1000) ELSE opened_at END
            WHERE village=$1 AND level=$2", &[&v,&level,&due]).await.map_err(busy)?;
    } else {
        tx.execute("UPDATE frontier_village_facilities SET ready_at=to_timestamp($4::bigint::double precision/1000),
            opened_at=CASE WHEN level=1 THEN to_timestamp($4::bigint::double precision/1000) ELSE opened_at END
            WHERE village=$1 AND kind=$2 AND level=$3", &[&v,&kind,&level,&due]).await.map_err(busy)?;
    }
    Ok(
        json!({"project_id":id,"kind":kind,"remaining_work_ms":(left+99)/100,"finish_at_ms":due,
        "effective_rate_percent":construction::progress(left,&skills,0).2}),
    )
}

async fn roster(tx: &Transaction<'_>, id: &str) -> Result<Vec<tokio_postgres::Row>> {
    Ok(tx.query("SELECT worker,initial_skill_ms+worked_ms FROM frontier_public_helpers WHERE project=$1 AND left_ms IS NULL ORDER BY worker",
        &[&id]).await.map_err(busy)?)
}

async fn settle_worker(tx: &Transaction<'_>, who: &str, stop: bool) -> Result<()> {
    let Some(r)=tx.query_opt("SELECT j.id,v.id FROM frontier_public_helpers h JOIN frontier_public_projects j ON j.id=h.project
        JOIN frontier_villages v ON v.id=j.village WHERE h.worker=$1 AND h.left_ms IS NULL AND ($2 OR j.due_ms<=construction_ms())
        FOR UPDATE OF v", &[&who,&stop]).await.map_err(busy)? else {return Ok(());};
    advance(tx, r.get(0), stop.then_some((who, None))).await?;
    Ok(())
}

pub(super) async fn finish(tx: &Transaction<'_>, who: &str) -> Result<()> {
    settle_worker(tx, who, false).await
}
pub(super) async fn leave(tx: &Transaction<'_>, who: &str) -> Result<()> {
    settle_worker(tx, who, true).await
}

pub(super) async fn stays_on_site(tx: &Transaction<'_>, who: &str, x: i32, y: i32) -> Result<bool> {
    Ok(tx.query_one("SELECT EXISTS(SELECT FROM frontier_public_helpers h JOIN frontier_public_projects j ON j.id=h.project
        JOIN LATERAL (SELECT x,y,8 AS w,6 AS h FROM frontier_village_markets WHERE village=j.village AND j.kind='market'
            UNION ALL SELECT x,y,size,size FROM frontier_village_facilities WHERE village=j.village AND kind=j.kind) s ON true
        WHERE h.worker=$1 AND h.left_ms IS NULL AND greatest(0,s.x-$2,$2-s.x-s.w+1)+greatest(0,s.y-$3,$3-s.y-s.h+1)<=1)",
        &[&who,&x,&y]).await.map_err(busy)?.get(0))
}

pub(super) async fn describe(tx: &Transaction<'_>, who: &str, data: &mut Value) -> Result<()> {
    let active=tx.query_opt("SELECT jsonb_build_object('work_id',h.work_id,'type','village.project.assist','project_id',j.id,
        'kind',j.kind,'finish_at_ms',j.due_ms) FROM frontier_public_helpers h JOIN frontier_public_projects j ON j.id=h.project
        WHERE h.worker=$1 AND h.left_ms IS NULL", &[&who]).await.map_err(busy)?;
    if let Some(r) = active {
        data["work"] = r.get(0);
        data["allowed_actions"] = json!([
            "appearance.publish",
            "move.step",
            "move.teleport",
            "work.stop"
        ]);
    } else if data["work"].is_null()
        && data["village"].is_object()
        && let Some(actions) = data["allowed_actions"].as_array_mut()
    {
        actions.push(json!("village.project.assist"));
    }
    Ok(())
}

fn closed() -> super::ApiError {
    conflict("PROJECT_CLOSED", "没有正在施工的公共工程")
}
