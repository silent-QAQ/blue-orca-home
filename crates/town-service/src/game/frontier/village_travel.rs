use super::{CENTER, Result, busy, conflict, invalid, world};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) async fn directory(
    tx: &Transaction<'_>,
    who: &str,
    world: &str,
    after: &str,
) -> Result<Value> {
    let r=tx.query_one("SELECT coalesce(jsonb_agg(to_jsonb(q) ORDER BY q.id),'[]'::jsonb) FROM (
        SELECT v.id,v.name,v.visit_mode FROM frontier_villages v WHERE v.world_id=$2 AND v.id>$3 AND (
          EXISTS(SELECT FROM frontier_village_members WHERE village=v.id AND resident=$1) OR
          ((v.visit_mode='public' OR v.visit_mode='invite' AND EXISTS(
           SELECT FROM frontier_village_travel_invites WHERE village=v.id AND resident=$1)) AND EXISTS(
           SELECT FROM frontier_village_facilities WHERE village=v.id AND kind='plaza' AND opened_at<=statement_timestamp())))
        ORDER BY v.id LIMIT 65) q", &[&who,&world,&after]).await.map_err(busy)?;
    let mut entries: Vec<Value> = r.get::<_, Value>(0).as_array().cloned().unwrap_or_default();
    let next = if entries.len() > 64 {
        entries.pop();
        entries.last().map(|r| r["id"].clone()).unwrap_or_default()
    } else {
        Value::Null
    };
    Ok(json!({"villages":entries,"next_after":next}))
}

pub(super) async fn configure(
    tx: &Transaction<'_>,
    who: &str,
    kind: &str,
    args: Value,
) -> Result<Value> {
    let r=tx.query_opt("SELECT v.id,v.world_id FROM frontier_villages v JOIN players p ON p.world_id=v.world_id
        WHERE v.mayor=$1 AND p.id=$1 FOR UPDATE OF v", &[&who]).await.map_err(busy)?
        .ok_or_else(||conflict("NO_PERMISSION","只有本世界的村长可以管理访客"))?;
    let (v, w): (&str, &str) = (r.get(0), r.get(1));
    if kind == "village.travel.configure" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Mode {
            mode: String,
        }
        let m: Mode = serde_json::from_value(args).map_err(|_| invalid("请指定访客传送模式"))?;
        if !matches!(m.mode.as_str(), "members" | "public" | "invite") {
            return Err(invalid("未知访客模式"));
        }
        if m.mode != "members"
            && tx
                .query_opt(
                    "SELECT village FROM frontier_village_facilities WHERE village=$1
            AND kind='plaza' AND opened_at<=statement_timestamp()",
                    &[&v],
                )
                .await
                .map_err(busy)?
                .is_none()
        {
            return Err(conflict(
                "FACILITY_UNAVAILABLE",
                "广场完工后才可开放访客传送",
            ));
        }
        tx.execute(
            "UPDATE frontier_villages SET visit_mode=$2 WHERE id=$1",
            &[&v, &m.mode],
        )
        .await
        .map_err(busy)?;
        Ok(json!({"mode":m.mode}))
    } else {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Invite {
            resident: String,
            allowed: bool,
        }
        let i: Invite =
            serde_json::from_value(args).map_err(|_| invalid("请指定访客和授权状态"))?;
        if i.resident.is_empty() || i.resident.len() > 128 {
            return Err(invalid("访客编号无效"));
        }
        if i.allowed {
            if tx
                .query_opt(
                    "SELECT id FROM players WHERE id=$1 AND world_id=$2 AND NOT suspended",
                    &[&i.resident, &w],
                )
                .await
                .map_err(busy)?
                .is_none()
            {
                return Err(conflict(
                    "VISITOR_UNAVAILABLE",
                    "访客必须在同一世界且未被停用",
                ));
            }
            tx.execute(
                "INSERT INTO frontier_village_travel_invites VALUES($1,$2) ON CONFLICT DO NOTHING",
                &[&v, &i.resident],
            )
            .await
            .map_err(busy)?;
        } else {
            tx.execute(
                "DELETE FROM frontier_village_travel_invites WHERE village=$1 AND resident=$2",
                &[&v, &i.resident],
            )
            .await
            .map_err(busy)?;
        }
        Ok(json!({"resident":i.resident,"allowed":i.allowed}))
    }
}

pub(super) async fn target(
    tx: &Transaction<'_>,
    who: &str,
    w: &str,
    id: &str,
    seed: u64,
) -> Result<(i32, i32)> {
    let r=tx.query_opt("SELECT x,y,entry_x,entry_y,visit_mode FROM frontier_villages WHERE id=$1 AND world_id=$2 FOR UPDATE",
         &[&id,&w]).await.map_err(busy)?.ok_or_else(denied)?;
    let member=tx.query_opt("SELECT resident FROM frontier_village_members WHERE resident=$1 AND village=$2 FOR SHARE",
        &[&who,&id]).await.map_err(busy)?.is_some();
    if member {
        if let (Some(x), Some(y)) = (r.get(2), r.get(3)) {
            return Ok((x, y));
        }
        let entry = reserve(tx, w, seed, (r.get(0), r.get(1))).await?;
        tx.execute(
            "UPDATE frontier_villages SET entry_x=$2,entry_y=$3 WHERE id=$1",
            &[&id, &entry.0, &entry.1],
        )
        .await
        .map_err(busy)?;
        return Ok(entry);
    }
    let mode: &str = r.get(4);
    if mode!="public" && (mode!="invite" || tx.query_opt("SELECT resident FROM frontier_village_travel_invites WHERE village=$1 AND resident=$2",
        &[&id,&who]).await.map_err(busy)?.is_none()) {return Err(denied());}
    let plaza=tx.query_opt("SELECT x,y FROM frontier_village_facilities WHERE village=$1 AND kind='plaza' AND opened_at<=statement_timestamp()",
        &[&id]).await.map_err(busy)?.ok_or_else(denied)?;
    let (x, y): (i32, i32) = (plaza.get(0), plaza.get(1));
    select(tx, w, seed, (x, y), (x + 7, y + 7), (x + 3, y + 3), false).await
}

fn denied() -> super::ApiError {
    conflict("VILLAGE_TRAVEL_DENIED", "该村庄未向你开放传送")
}

pub(super) async fn reserve(
    tx: &Transaction<'_>,
    w: &str,
    seed: u64,
    center: (i32, i32),
) -> Result<(i32, i32)> {
    let (x, y) = center;
    select(tx, w, seed, (x - 8, y - 8), (x + 8, y + 8), center, true).await
}

async fn select(
    tx: &Transaction<'_>,
    w: &str,
    seed: u64,
    lo: (i32, i32),
    hi: (i32, i32),
    center: (i32, i32),
    reserve: bool,
) -> Result<(i32, i32)> {
    world::lock_area(tx, w, lo, hi).await?;
    let land = world::overlays(tx, w, lo, hi).await?;
    let mut candidates: Vec<_> = (lo.1..=hi.1)
        .flat_map(|y| (lo.0..=hi.0).map(move |x| (x, y)))
        .collect();
    candidates.sort_unstable_by_key(|&(x, y)| ((x - center.0).abs() + (y - center.1).abs(), y, x));
    candidates
        .into_iter()
        .find(|&(x, y)| {
            let o = land.iter().find(|o| o.x == x && o.y == y);
            let c = world::cell(seed, x, y, o);
            !c.blocked
                && (!reserve
                    || !world::protected(x, y)
                        && !o.is_some_and(|o| {
                            o.dwelling.is_some()
                                || o.project.is_some()
                                || o.working
                                || o.farm.is_some()
                                || o.market.is_some()
                                || o.facility.is_some()
                                || o.entry
                        }))
        })
        .ok_or_else(|| conflict("NO_LANDING", "未找到可通行的村庄落点"))
}

pub(super) async fn settings(tx: &Transaction<'_>, id: &str) -> Result<Value> {
    Ok(tx
        .query_one(
            "SELECT jsonb_build_object('mode',visit_mode,'entry_x',entry_x-$2,'entry_y',entry_y-$2)
        FROM frontier_villages WHERE id=$1",
            &[&id, &CENTER],
        )
        .await
        .map_err(busy)?
        .get(0))
}
